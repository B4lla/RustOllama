//! Explicit local-owner history IPC laboratory. Not application authentication.
//! Explicit operator-granted conversations. Separate admin grant for lifecycle operations; no provider or tool dispatch.
use ai_domain::{ConversationId,MessageId};
use ai_ipc::{control::ControlError,history::{self,ChatInfo,ChatState,Code,Entry,Operation,Reply,Request},linux};
use ai_persistence::{ChatDescription,Instance,MessageRole,StoreError};
use crate::stop_signals::StopSignals;
use std::{ffi::OsString,io::{self,Read},path::Path};

fn info(d:ChatDescription)->ChatInfo{
    match d{
        ChatDescription::Absent=>ChatInfo{state:ChatState::Absent as i32,..Default::default()},
        ChatDescription::Deleted=>ChatInfo{state:ChatState::Deleted as i32,..Default::default()},
        ChatDescription::Live{title,last_sequence}=>ChatInfo{state:ChatState::Live as i32,title,last_sequence},
    }
}
pub(super) async fn list_grants(db:&Instance,uid:u32,grants:&[ConversationId],request:&Request)->Reply{
    let mut reply=Reply{version:history::VERSION,operation:request.operation,chat:request.chat.clone(),after:request.after,
        message_id:request.message_id.clone(),code:Code::Unavailable as i32,..Default::default()};
    if !matches!(history::validate_request(request),Ok(Operation::ListGrants))
        ||grants.is_empty()||grants.len()>history::MAX_CHAT_GRANTS
        ||grants.iter().enumerate().any(|(i,g)|grants[..i].contains(g)){
        return reply;
    }
    // This is the host's explicit grant list, not an unrestricted owner catalog.
    // The local owner must still exist; each subsequent operation rechecks scope.
    if !matches!(db.local_owner_id(uid).await,Ok(Some(_))){return reply;}
    let mut metadata=Vec::with_capacity(grants.len());
    for id in grants{
        let Ok(description)=db.describe_conversation(uid,id).await else{return reply;};
        metadata.push(history::GrantInfo{id:id.as_str().to_owned(),info:Some(info(description))});
    }
    reply.grants=grants.iter().map(|g|g.as_str().to_owned()).collect();
    reply.grant_info=metadata;
    reply.code=Code::Ok as i32;reply
}
pub(super) async fn dispatch(db:&mut Instance,uid:u32,grant:&ConversationId,admin:bool,request:Request)->Reply{
    if request.operation==Operation::ListGrants as i32{return list_grants(db,uid,std::slice::from_ref(grant),&request).await;}
    let mut reply=Reply{version:history::VERSION,operation:request.operation,chat:request.chat.clone(),after:request.after,
        message_id:request.message_id.clone(),code:Code::Unavailable as i32,..Default::default()};
    let result=async{
        let op=history::validate_request(&request).map_err(|_|StoreError::InvalidHistory)?;
        let chat=ConversationId::parse(&request.chat).map_err(|_|StoreError::InvalidHistory)?;
        if &chat!=grant{return Err(StoreError::HistoryUnavailable);}
        if matches!(op,Operation::Describe|Operation::Create|Operation::Rename|Operation::Delete){
            if !admin{return Err(StoreError::HistoryUnavailable);}
            let current=info(db.describe_conversation(uid,&chat).await?);
            if op!=Operation::Describe{
                // Single serialized host and exclusive Instance lease. Never replay a
                // stale lifecycle write; after a missing reply, describe again.
                if request.expected.as_ref()!=Some(&current){return Err(StoreError::HistoryUnavailable);}
                match op{
                    Operation::Create=>db.create_named_conversation(uid,&chat,request.title.as_deref().ok_or(StoreError::InvalidHistory)?,crate::now_ms()?).await?,
                    Operation::Rename=>db.rename_conversation(uid,&chat,request.title.as_deref().ok_or(StoreError::InvalidHistory)?).await?,
                    Operation::Delete=>db.delete_conversation(uid,&chat,crate::now_ms()?).await?,
                    _=>return Err(StoreError::InvalidHistory),
                }
            }
            reply.chat_info=Some(info(db.describe_conversation(uid,&chat).await?));
            return Ok(());
        }
        if !db.history_available(uid,&chat).await?{return Err(StoreError::HistoryUnavailable);}
        match op{
            Operation::ReadPage=>{
                let mut rows=db.read_messages(uid,&chat,request.after,history::PAGE_SIZE+1).await?;
                if rows.len()>history::PAGE_SIZE as usize{
                    rows.truncate(history::PAGE_SIZE as usize);reply.next=rows.last().map(|m|m.sequence);
                }
                reply.entries=rows.into_iter().map(|m|Entry{sequence:m.sequence,id:m.id.as_str().into(),
                    role:m.role.as_str().into(),body:m.body,created_ms:m.created_ms}).collect();
            }
            Operation::SearchPage=>{
                // Scan at most one bounded window; do not make a sparse search
                // monopolize the serialized host or return unrelated bodies.
                let rows=db.read_messages(uid,&chat,request.after,history::SEARCH_SCAN_SIZE+1).await?;
                let count=rows.len();let mut scanned=0usize;let mut last=request.after;
                for m in rows.into_iter().take(history::SEARCH_SCAN_SIZE as usize){
                    scanned+=1;last=m.sequence;
                    if m.body.contains(&request.body)&&(request.message_id.is_empty()||m.role.as_str()==request.message_id){
                        reply.entries.push(Entry{sequence:m.sequence,id:m.id.as_str().into(),role:m.role.as_str().into(),body:m.body,created_ms:m.created_ms});
                        if reply.entries.len()==history::PAGE_SIZE as usize{break;}
                    }
                }
                if scanned<count{reply.next=Some(last);}
            }
            Operation::AppendUser=>{
                let id=MessageId::parse(&request.message_id).map_err(|_|StoreError::InvalidHistory)?;
                reply.committed_sequence=db.append_message(uid,&chat,&id,MessageRole::User,&request.body,crate::now_ms()?).await?;
            }
            _=>return Err(StoreError::InvalidHistory),
        }
        Ok::<(),StoreError>(())
    }.await;
    if result.is_ok(){reply.code=Code::Ok as i32;}else{reply.entries.clear();reply.next=None;reply.committed_sequence=0;reply.chat_info=None;}
    reply
}
pub(super) async fn validate_grant(db:&Instance,uid:u32,grant:&ConversationId,admin:bool)->Result<(),StoreError>{
    if admin{let _=db.describe_conversation(uid,grant).await?;}
    else if !db.history_available(uid,grant).await?{return Err(StoreError::HistoryUnavailable);}
    Ok(())
}
pub(super) async fn serve(dir:&Path,grant:ConversationId,admin:bool)->Result<(),Box<dyn std::error::Error>>{
    let mut signals=StopSignals::register()?;let dir=linux::checked_directory(dir)?;
    let uid=linux::local_uid()?;let mut db=Instance::open(&dir).await?;
    let result=async{
        validate_grant(&db,uid,&grant,admin).await?;
        if signals.stop_pending().await{return Ok(());}
        let listener=linux::Listener::bind_history(&dir)?;
        println!("history_ipc=ready scope=one_chat admin={admin} provider_invoked=false");
        loop{
            let accepted=tokio::select!{biased;_=signals.wait()=>break,result=listener.accept()=>result};
            match accepted{
                Ok(peer)=>{let db=&mut db;let grant=&grant;let _=linux::history_session(peer,|uid,request|dispatch(db,uid,grant,admin,request)).await;}
                Err(ControlError::Identity)=>continue,
                Err(e)=>return Err(e.into()),
            }
        }
        Ok::<(),Box<dyn std::error::Error>>(())
    }.await;
    db.close().await;result
}
pub(super) async fn run(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    if let [cmd,dir]=args{
        if cmd=="lab-history-grants"{
            let r=Request{version:history::VERSION,operation:Operation::ListGrants as i32,..Default::default()};
            let reply=linux::history_request(Path::new(dir),r).await?;
            if reply.code!=Code::Ok as i32{return Err(StoreError::HistoryUnavailable.into());}
            for id in reply.grants{
                if let Some(i)=reply.grant_info.iter().find(|m|m.id==id).and_then(|m|m.info.as_ref()){
                    let state=match ChatState::try_from(i.state){Ok(ChatState::Live)=>"live",Ok(ChatState::Absent)=>"absent",Ok(ChatState::Deleted)=>"deleted",_=>return Err(StoreError::Integrity.into())};
                    println!("grant={id} state={state} last_sequence={} title={}",i.last_sequence,i.title.as_deref().map_or_else(||"--untitled".into(),|t|t.escape_default().to_string()));
                }else{println!("grant={id} state=unobserved");}
            }
            return Ok(true);
        }
    }
    let [cmd,dir,chat,rest @ ..]=args else{return Ok(false);};
    if cmd=="lab-history-describe"||cmd=="lab-history-create"||cmd=="lab-history-rename"||cmd=="lab-history-delete"{return admin_client(args).await;}
    if cmd!="lab-history-read"&&cmd!="lab-history-append"&&cmd!="lab-history-search"{return Ok(false);}
    let chat:ConversationId=crate::parse_id(chat)?;
    let mut r=Request{version:history::VERSION,chat:chat.as_str().into(),..Default::default()};
    match (cmd.to_str(),rest){
        (Some("lab-history-read"),[after])=>{r.operation=Operation::ReadPage as i32;r.after=crate::parse_number(after)?;}
        (Some("lab-history-search"),[after,role])=>{
            r.operation=Operation::SearchPage as i32;r.after=crate::parse_number(after)?;
            r.message_id=if role=="all"{String::new()}else{role.to_str().ok_or(StoreError::InvalidHistory)?.into()};
            let mut bytes=Vec::new();io::stdin().lock().take((history::MAX_SEARCH_BYTES+1) as u64).read_to_end(&mut bytes)?;
            r.body=String::from_utf8(bytes).map_err(|_|StoreError::InvalidHistory)?;
        }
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

fn title_arg(s:&OsString)->Result<Option<String>,StoreError>{
    // Explicit no-title marker; use stdin for a new title, not a command argument.
    let s=s.to_str().ok_or(StoreError::InvalidHistory)?;
    if s=="--untitled"{Ok(None)}else{Ok(Some(s.into()))}
}
async fn admin_client(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,chat,rest @ ..]=args else{return Err(StoreError::InvalidHistory.into());};
    let chat:ConversationId=crate::parse_id(chat)?;
    let mut r=Request{version:history::VERSION,chat:chat.as_str().into(),..Default::default()};
    match (cmd.to_str(),rest){
        (Some("lab-history-describe"),[])=>r.operation=Operation::Describe as i32,
        (Some("lab-history-create"),[confirm]) if confirm=="--confirm"=>{
            r.operation=Operation::Create as i32;r.expected=Some(ChatInfo{state:ChatState::Absent as i32,..Default::default()});
            r.title=Some(crate::history::read_label(history::MAX_TITLE,StoreError::InvalidConversationTitle)?);r.confirm=true;
        }
        (Some("lab-history-rename"|"lab-history-delete"),[title,sequence,confirm]) if confirm=="--confirm"=>{
            r.expected=Some(ChatInfo{state:ChatState::Live as i32,title:title_arg(title)?,last_sequence:crate::parse_number(sequence)?});
            if cmd=="lab-history-rename"{r.operation=Operation::Rename as i32;r.title=Some(crate::history::read_label(history::MAX_TITLE,StoreError::InvalidConversationTitle)?);}
            else{r.operation=Operation::Delete as i32;}r.confirm=true;
        }
        _=>return Err(StoreError::InvalidHistory.into()),
    }
    let reply=linux::history_request(Path::new(dir),r).await?;
    if reply.code!=Code::Ok as i32{return Err(io::Error::other("history admin unavailable; describe before deciding on another write").into());}
    let i=reply.chat_info.ok_or(StoreError::Integrity)?;
    let state=match ChatState::try_from(i.state){Ok(ChatState::Live)=>"live",Ok(ChatState::Absent)=>"absent",Ok(ChatState::Deleted)=>"deleted",_=>return Err(StoreError::Integrity.into())};
    println!("chat_state={state} last_sequence={} title={}",i.last_sequence,i.title.as_deref().map_or_else(||"--untitled".into(),|t|t.escape_default().to_string()));
    Ok(true)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[tokio::test]async fn admin_grant_fences_tombstone_and_stale_review()->Result<(),Box<dyn std::error::Error>>{
        let dir=tempfile::tempdir()?;use std::{fs,os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;
        let mut db=Instance::initialize(dir.path()).await?;let uid=linux::local_uid()?;
        db.bind_local_owner(uid,&ai_domain::OwnerId::parse("owner")?).await?;
        let chat=ConversationId::parse("chat")?;
        let absent=ChatInfo{state:ChatState::Absent as i32,..Default::default()};
        let mut r=Request{version:history::VERSION,chat:"chat".into(),operation:Operation::Create as i32,title:Some("First".into()),expected:Some(absent),confirm:true,..Default::default()};
        assert_eq!(dispatch(&mut db,uid,&chat,false,r.clone()).await.code,Code::Unavailable as i32);
        let live=dispatch(&mut db,uid,&chat,true,r.clone()).await.chat_info.ok_or(StoreError::Integrity)?;
        assert_eq!(live.state,ChatState::Live as i32);
        assert_eq!(dispatch(&mut db,uid,&chat,true,r.clone()).await.code,Code::Unavailable as i32);
        r.operation=Operation::Rename as i32;r.expected=Some(live.clone());r.title=Some("Second".into());
        let renamed=dispatch(&mut db,uid,&chat,true,r.clone()).await.chat_info.ok_or(StoreError::Integrity)?;
        assert_eq!(renamed.title.as_deref(),Some("Second"));
        r.operation=Operation::Delete as i32;r.title=None;
        assert_eq!(dispatch(&mut db,uid,&chat,true,r.clone()).await.code,Code::Unavailable as i32);
        r.expected=Some(renamed);
        db.append_message(uid,&chat,&MessageId::parse("m")?,MessageRole::User,"body",crate::now_ms()?).await?;
        assert_eq!(dispatch(&mut db,uid,&chat,true,r.clone()).await.code,Code::Unavailable as i32);
        r.expected=Some(info(db.describe_conversation(uid,&chat).await?));
        let deleted=dispatch(&mut db,uid,&chat,true,r.clone()).await.chat_info.ok_or(StoreError::Integrity)?;
        assert_eq!(deleted.state,ChatState::Deleted as i32);
        r.operation=Operation::Create as i32;r.title=Some("First".into());r.expected=Some(ChatInfo{state:ChatState::Absent as i32,..Default::default()});
        assert_eq!(dispatch(&mut db,uid,&chat,true,r).await.code,Code::Unavailable as i32);
        db.close().await;Ok(())
    }
    #[tokio::test]async fn search_sparse_windows_respect_chat_uid_role_and_tombstone()->Result<(),Box<dyn std::error::Error>>{
        let dir=tempfile::tempdir()?;use std::{fs,os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;
        let mut db=Instance::initialize(dir.path()).await?;let uid=linux::local_uid()?;
        db.bind_local_owner(uid,&ai_domain::OwnerId::parse("owner")?).await?;
        let a=ConversationId::parse("a")?;let b=ConversationId::parse("b")?;
        db.create_conversation(uid,&a,1).await?;db.create_conversation(uid,&b,1).await?;
        for i in 0..15{db.append_message(uid,&a,&MessageId::parse(&format!("m{i}"))?,MessageRole::User,"other",1).await?;}
        db.append_message(uid,&a,&MessageId::parse("match")?,MessageRole::Assistant,"needle",1).await?;
        db.append_message(uid,&b,&MessageId::parse("hidden")?,MessageRole::Assistant,"needle",1).await?;
        let mut q=Request{version:history::VERSION,operation:Operation::SearchPage as i32,chat:"a".into(),body:"needle".into(),message_id:"assistant".into(),..Default::default()};
        let first=dispatch(&mut db,uid,&a,false,q.clone()).await;
        history::validate_reply(&q,&first)?;assert!(first.entries.is_empty());q.after=first.next.ok_or(StoreError::Integrity)?;
        let second=dispatch(&mut db,uid,&a,false,q.clone()).await;
        history::validate_reply(&q,&second)?;assert_eq!(second.entries.len(),1);assert_eq!(second.entries[0].id,"match");assert!(second.next.is_none());
        assert_eq!(dispatch(&mut db,uid.saturating_add(1),&a,false,q.clone()).await.code,Code::Unavailable as i32);
        q.chat="b".into();q.after=0;assert_eq!(dispatch(&mut db,uid,&a,false,q.clone()).await.code,Code::Unavailable as i32);
        q.chat="a".into();db.delete_conversation(uid,&a,2).await?;
        assert_eq!(dispatch(&mut db,uid,&a,false,q).await.code,Code::Unavailable as i32);
        db.close().await;Ok(())
    }
    #[tokio::test]async fn exact_grant_and_idempotent_append()->Result<(),Box<dyn std::error::Error>>{
        let dir=tempfile::tempdir()?;use std::{fs,os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;
        let mut db=Instance::initialize(dir.path()).await?;let uid=linux::local_uid()?;
        db.bind_local_owner(uid,&ai_domain::OwnerId::parse("owner")?).await?;
        let a=ConversationId::parse("a")?;let b=ConversationId::parse("b")?;
        db.create_conversation(uid,&a,1).await?;db.create_conversation(uid,&b,1).await?;
        let mut r=Request{version:history::VERSION,operation:Operation::AppendUser as i32,chat:"b".into(),message_id:"m".into(),body:"hello".into(),..Default::default()};
        assert_eq!(dispatch(&mut db,uid,&a,false,r.clone()).await.code,Code::Unavailable as i32);
        r.chat="a".into();let first=dispatch(&mut db,uid,&a,false,r.clone()).await;assert_eq!(first.code,Code::Ok as i32);
        assert_eq!(dispatch(&mut db,uid,&a,false,r.clone()).await.committed_sequence,first.committed_sequence);
        r.body="different".into();assert_eq!(dispatch(&mut db,uid,&a,false,r).await.code,Code::Unavailable as i32);
        let read=Request{version:history::VERSION,operation:Operation::ReadPage as i32,chat:"a".into(),..Default::default()};
        let result=dispatch(&mut db,uid,&a,false,read.clone()).await;assert_eq!(result.entries.len(),1);assert_eq!(result.entries[0].role,"user");
        assert_eq!(dispatch(&mut db,uid.saturating_add(1),&a,false,read.clone()).await.code,Code::Unavailable as i32);
        db.delete_conversation(uid,&a,crate::now_ms()?).await?;
        assert_eq!(dispatch(&mut db,uid,&a,false,read).await.code,Code::Unavailable as i32);
        db.close().await;Ok(())
    }
}
