//! Native consumer of the dedicated history RPC. Never opens SQLite.
//! No fallback to a fixture, offline database, provider or different conversation.
mod journal;
pub(crate) mod admin;
use std::sync::Arc;
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_domain::ConversationId;
use ai_ipc::{control::ControlError,history::{self,Code,Operation,Request,Reply},linux};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
/// Explicit, text-only checkpoint. No requests, credentials, attachments or
/// executable route/context settings are serialized.
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DraftEntry{
    pub chat:String,
    pub body:String,
    pub title:String,
    pub acknowledged:bool,
}
impl DraftEntry{
    fn valid(&self)->bool{
        ConversationId::parse(&self.chat).is_ok()&&self.body.len()<=crate::MAX_DRAFT_BYTES
            &&self.body.split('\n').count()<=32
            &&!self.body.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t'))
            &&self.title.len()<=history::MAX_TITLE&&!self.title.chars().any(char::is_control)
            &&(!self.acknowledged||!self.body.trim().is_empty())
    }
}
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,chat:ConversationId,chats:Vec<ConversationId>,journal:Option<Arc<journal::Journal>>}
impl Config{
    pub(crate) fn chat(&self)->&ConversationId{&self.chat}
    pub(crate) fn directory(&self)->&std::path::Path{&self.directory}
    fn index(&self)->Option<usize>{self.chats.iter().position(|c|c==&self.chat)}
    pub(crate) fn can_switch(&self,forward:bool)->bool{
        self.index().is_some_and(|i|if forward{i+1<self.chats.len()}else{i>0})
    }
    pub(crate) fn chats(&self)->&[ConversationId]{&self.chats}
    pub(crate) fn adopt_catalog(&self,observed:&GrantSnapshot)->io::Result<Self>{
        let invalid=||io::Error::other("catalog change blocked by active chat or durable records");
        if observed.configured!=self.chats||observed.observed==self.chats
            ||!observed.observed.contains(&self.chat)||observed.observed.is_empty()
            ||observed.observed.len()>history::MAX_CHAT_GRANTS
            ||observed.observed.iter().enumerate().any(|(i,id)|observed.observed[..i].contains(id)){
            return Err(invalid());
        }
        let next=Self{chats:observed.observed.clone(),..self.clone()};
        next.pending_chats()?;
        // Never silently rewrite or remove a durable checkpoint. It can be
        // explicitly cleared after restoring its drafts in RAM, then recreated
        // for the new scope. Pure reorder is compatible with existing records.
        if let Some(entries)=self.load_drafts()?{next.validate_drafts(&entries)?;}
        Ok(next)
    }
    pub(crate) fn checkpoint_enabled(&self)->bool{self.journal.is_some()}
    pub(crate) fn encrypted_journal(&self)->bool{self.journal.as_ref().is_some_and(|j|j.encrypted())}
    pub(crate) fn for_chat(&self,chat:&ConversationId)->Option<Self>{
        self.chats.contains(chat).then(||Self{chat:chat.clone(),..self.clone()})
    }
    fn pending_chats(&self)->io::Result<Vec<String>>{
        let Some(j)=&self.journal else{return Ok(Vec::new());};
        let pending=j.pending_chats()?;
        if pending.iter().any(|id|!self.chats.iter().any(|chat|chat.as_str()==id)){
            return Err(io::Error::other("pending history request outside configured grant set"));
        }
        Ok(pending)
    }
    #[cfg(test)]
    pub(crate) fn test_persist(&self,id:&str,body:&str)->io::Result<()>{
        let j=self.journal.as_ref().ok_or_else(||io::Error::other("journal required"))?;
        let request=self.append_request(id,body).map_err(|_|io::Error::other("invalid request"))?;
        j.persist(&request)
    }
    fn validate_drafts(&self,entries:&[DraftEntry])->io::Result<()>{
        if entries.len()!=self.chats.len()||entries.iter().any(|e|!e.valid())
            ||self.chats.iter().any(|c|entries.iter().filter(|e|e.chat==c.as_str()).count()!=1){
            return Err(io::Error::other("draft checkpoint does not match configured conversations"));
        }
        Ok(())
    }
    pub(crate) fn load_drafts(&self)->io::Result<Option<Vec<DraftEntry>>>{
        let Some(j)=&self.journal else{return Ok(None);};
        let Some(entries)=j.load_drafts()?else{return Ok(None);};
        self.validate_drafts(&entries)?;
        if !j.pending_chats()?.is_empty(){return Err(io::Error::other("draft checkpoint conflicts with pending outbox"));}
        Ok(Some(entries))
    }
    pub(crate) fn write_drafts(&self,entries:Option<&[DraftEntry]>)->io::Result<()>{
        let j=self.journal.as_ref().ok_or_else(||io::Error::other("durable outbox required"))?;
        // Never overwrite an unreadable or differently scoped checkpoint.
        self.load_drafts()?;
        if !j.pending_chats()?.is_empty(){return Err(io::Error::other("pending outbox"));}
        match entries{
            Some(entries)=>{self.validate_drafts(entries)?;j.save_drafts(entries)}
            None=>j.clear_drafts(),
        }
    }
    pub(crate) fn can_select(&self,index:u8)->bool{
        self.chats.get(usize::from(index)).is_some_and(|chat|chat!=&self.chat)
    }
    pub(crate) fn select(&mut self,index:u8)->bool{
        if !self.can_select(index){return false;}
        // All pending records must still belong to this explicit grant set.
        if self.pending_chats().is_err(){return false;}
        self.chat=self.chats[usize::from(index)].clone();true
    }
    pub(crate) fn switch(&mut self,forward:bool)->bool{
        if !self.can_switch(forward){return false;}
        let Some(i)=self.index()else{return false;};
        let next=if forward{i+1}else{i-1};
        u8::try_from(next).ok().is_some_and(|index|self.select(index))
    }
    pub(crate) fn scope_line(&self,l:Locale)->String{
        let label=if l==Locale::Es{"Destino IPC seleccionado (lista local, permiso validado por daemon)"}else{"Selected IPC destination (local list, grant checked by daemon)"};
        format!("{label}: {} ({}/{})",self.chat.as_str(),self.index().map_or(1,|i|i+1),self.chats.len().max(1))
    }
    pub(crate) fn append_request(&self,id:&str,body:&str)->Result<Request,Failure>{
        let r=Request{version:history::VERSION,operation:Operation::AppendUser as i32,chat:self.chat.as_str().into(),
            message_id:id.into(),body:body.into(),..Default::default()};
        history::validate_request(&r).map_err(|_|Failure::Invalid)?;
        Ok(r)
    }
    fn append(&self,request:Request)->Result<u64,Failure>{
        if request.chat!=self.chat.as_str()||history::validate_request(&request).ok()!=Some(Operation::AppendUser){return Err(Failure::Invalid);}
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
        let reply=rt.block_on(linux::history_request(&self.directory,request)).map_err(|_|Failure::Io)?;
        if reply.code!=Code::Ok as i32||reply.committed_sequence==0{return Err(Failure::Invalid);}
        Ok(reply.committed_sequence)
    }
    pub(crate) fn discover(&self,cancel:&AtomicBool)->Result<GrantSnapshot,Failure>{
        catalog_capture::check(cancel)?;
        let (observed,metadata)=discover_grants(&self.directory).map_err(|_|Failure::Io)?;
        catalog_capture::check(cancel)?;
        Ok(GrantSnapshot{observed,metadata,configured:self.chats.clone()})
    }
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
        Ok(Snapshot::new(reply))
    }
    pub(crate) fn run_page(&self,query:PageQuery,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        let mut snapshot=if let Some((text,role))=&query.search{
            catalog_capture::check(cancel)?;
            let request=Request{version:history::VERSION,operation:Operation::SearchPage as i32,chat:self.chat.as_str().into(),
                after:query.after,body:text.clone(),message_id:role.clone(),..Default::default()};
            let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
            let reply=rt.block_on(linux::history_request(&self.directory,request)).map_err(|_|Failure::Io)?;
            catalog_capture::check(cancel)?;
            if reply.code!=Code::Ok as i32{return Err(Failure::Invalid);}
            Snapshot::new(reply)
        }else{self.run(query.after,cancel)?};
        if let Some(expected)=query.open_match{
            if snapshot.reply.entries.first()!=Some(&expected){return Err(Failure::Invalid);}
        }
        snapshot.previous=query.previous;snapshot.search=query.search;
        Ok(snapshot)
    }
    pub(crate) fn run_receipt(&self,receipt:ReceiptRead,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        if receipt.chat!=self.chat.as_str(){return Err(Failure::Invalid);}
        let mut snapshot=self.run(receipt.sequence.checked_sub(1).ok_or(Failure::Invalid)?,cancel)?;
        receipt.verify(&snapshot)?;
        snapshot.verified_sequence=Some(receipt.sequence);
        Ok(snapshot)
    }
    /// Read only the saved history following an independently verified append
    /// receipt. This does not publish runtime output or prove causal linkage.
    pub(crate) fn run_after_receipt(&self,receipt:ReceiptRead,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        let sequence=receipt.sequence;
        let verified=self.run_receipt(receipt,cancel)?;
        let query=verified.after_verified_receipt(self,sequence).ok_or(Failure::Invalid)?;
        catalog_capture::check(cancel)?;
        let mut snapshot=self.run_page(query,cancel)?;
        snapshot.verified_sequence=Some(sequence);
        Ok(snapshot)
    }
}
fn discover_grants(directory:&std::path::Path)->io::Result<(Vec<ConversationId>,Vec<history::GrantInfo>)>{
    let invalid=||io::Error::other("daemon conversation grants unavailable");
    let r=Request{version:history::VERSION,operation:Operation::ListGrants as i32,..Default::default()};
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let reply=rt.block_on(linux::history_request(directory,r)).map_err(|_|invalid())?;
    if reply.code!=Code::Ok as i32{return Err(invalid());}
    let ids=history::parse_chat_grants(&reply.grants.join(",")).map_err(|_|invalid())?;
    Ok((ids,reply.grant_info))
}
#[derive(Clone)]
pub(crate) struct GrantSnapshot{observed:Vec<ConversationId>,metadata:Vec<history::GrantInfo>,configured:Vec<ConversationId>}
impl GrantSnapshot{
    pub(crate) fn observed(&self)->&[ConversationId]{&self.observed}
    #[cfg(test)]
    pub(crate) fn test_observation(config:&Config,raw:&str)->io::Result<Self>{
        let observed=history::parse_chat_grants(raw).map_err(|_|io::Error::other("invalid test grant list"))?;
        Ok(Self{configured:config.chats().to_vec(),observed,metadata:Vec::new()})
    }
    pub(crate) fn tab_label(&self,id:&ConversationId,l:Locale)->String{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let canonical=id.as_str().escape_default().to_string();
        if !self.observed.contains(id){return format!("{canonical} · {}",tr("not in last grant list","fuera del último permiso"));}
        let Some(info)=self.metadata.iter().find(|m|m.id==id.as_str()).and_then(|m|m.info.as_ref())else{return canonical;};
        match history::ChatState::try_from(info.state){
            Ok(history::ChatState::Live)=>match &info.title{
                Some(title)=>format!("{} · {canonical} ({})",title.escape_default(),tr("last observed","última consulta")),
                None=>format!("{canonical} · {}",tr("last observed live","activa en última consulta")),
            },
            Ok(history::ChatState::Absent)=>format!("{canonical} · {}",tr("last observed absent","no creada en última consulta")),
            Ok(history::ChatState::Deleted)=>format!("{canonical} · {}",tr("last observed deleted","eliminada en última consulta")),
            _=>canonical,
        }
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![tr("Daemon conversation grants (read-only observation)","Permisos de conversación del daemon (observación de solo lectura)").into()];
        for id in &self.observed{
            let local=if self.configured.contains(id){tr("configured tab","pestaña configurada")}else{tr("not in local tabs","fuera de pestañas locales")};
            rows.push(format!("{} · {local}",id.as_str().escape_default()));
            let Some(info)=self.metadata.iter().find(|m|m.id==id.as_str()).and_then(|m|m.info.as_ref())else{
                rows.push(tr("Conversation state not observed","Estado de conversación no observado").into());continue;
            };
            let state=match history::ChatState::try_from(info.state){
                Ok(history::ChatState::Live)=>tr("Live","Activa"),
                Ok(history::ChatState::Absent)=>tr("Absent","No creada"),
                Ok(history::ChatState::Deleted)=>tr("Deleted","Eliminada"),
                _=>tr("Unknown","Desconocida"),
            };
            rows.push(format!("{}: {state}",tr("Observed state","Estado observado")));
            if info.state==history::ChatState::Live as i32{
                rows.push(format!("{}: {}",tr("Title","Título"),info.title.as_deref().map_or_else(||tr("Untitled","Sin título").to_owned(),|t|t.escape_default().to_string())));
                rows.push(format!("{}: {}",tr("Last sequence","Última secuencia"),info.last_sequence));
            }
        }
        for id in &self.configured{
            if !self.observed.contains(id){rows.push(format!("{} · {}",id.as_str().escape_default(),tr("not granted by current daemon","sin permiso del daemon actual")));}
        }
        rows.push(tr("Apply observed tabs explicitly. Keep the active chat; removed tabs must have no drafts or pending writes. Existing durable checkpoints must match the new scope. Every operation is still checked by the daemon.","Aplica explícitamente las pestañas observadas. Conserva el chat activo; las pestañas retiradas no pueden tener borradores ni escrituras pendientes. Los puntos de control durables deben coincidir con el nuevo ámbito. El daemon sigue comprobando cada operación.").into());
        rows
    }
}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--history-ipc").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--history-ipc requires absolute daemon directory, one to sixteen comma-separated chat IDs or --discover and optionally --durable-outbox <dir> or --encrypted-outbox <dir> <key-file> for one pending message per chat");
    let i=positions[0];if positions.len()!=1||i==0{return Err(invalid());}
    let tail=args.split_off(i);let [_,dir,chat,extra @ ..]=tail.as_slice()else{return Err(invalid());};
    let directory=PathBuf::from(dir);if !directory.is_absolute(){return Err(invalid());}
    let chats=if chat=="--discover"{discover_grants(&directory)?.0}else{history::parse_chat_grants(chat.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?};
    let mut chat=chats.first().ok_or_else(invalid)?.clone();
    let journal=match extra{
        []=>None,
        [flag,root] if flag=="--durable-outbox"&&PathBuf::from(root).is_absolute()=>Some(Arc::new(journal::Journal::open(&PathBuf::from(root),&directory)?)),
        [flag,root,key] if flag=="--encrypted-outbox"&&PathBuf::from(root).is_absolute()&&PathBuf::from(key).is_absolute()=>Some(Arc::new(journal::Journal::open_encrypted(&PathBuf::from(root),&directory,&PathBuf::from(key))?)),
        _=>return Err(invalid()),
    };
    // Recover all records under the explicit grant set; prefer the first
    // pending chat in configured order, without adding any grant.
    if let Some(j)=&journal{
        let pending=j.pending_chats()?;
        if pending.iter().any(|id|!chats.iter().any(|c|c.as_str()==id)){return Err(invalid());}
        if let Some(first)=chats.iter().find(|c|pending.iter().any(|id|c.as_str()==id)){
            chat=first.clone();
        }
    }
    let config=Config{directory,chat,chats,journal};
    config.pending_chats()?;
    Ok((args,Some(config)))
}
pub(crate) struct ReceiptRead{chat:String,id:String,body:String,sequence:u64}
impl ReceiptRead{
    fn verify(&self,snapshot:&Snapshot)->Result<(),Failure>{
        if snapshot.reply.chat!=self.chat||self.sequence.checked_sub(1)!=Some(snapshot.reply.after)
            ||!snapshot.reply.entries.first().is_some_and(|m|m.sequence==self.sequence&&m.id==self.id&&m.role=="user"&&m.body==self.body){
            return Err(Failure::Invalid);
        }
        Ok(())
    }
}
const MAX_PAGE_CURSORS:usize=64;
const BODY_PAGE_CHARS:usize=128;
pub(crate) struct PageQuery{after:u64,previous:Vec<u64>,search:Option<(String,String)>,open_match:Option<history::Entry>}
#[derive(Clone,Copy)]
pub(crate) enum PageMove{First,Previous,Next,Refresh,AfterLast,OpenMatch}
#[derive(Clone,Copy)]
pub(crate) enum DetailMove{PreviousMessage,NextMessage,PreviousBody,NextBody,Close}
pub(crate) struct Snapshot{reply:Reply,display:crate::Display,verified_sequence:Option<u64>,previous:Vec<u64>,search:Option<(String,String)>,selected:Option<usize>,body_offset:usize}
impl PageQuery{
    pub(crate) fn first()->Self{Self{after:0,previous:Vec::new(),search:None,open_match:None}}
    pub(crate) fn search(query:&str,scope:crate::ChatScope)->Option<Self>{
        let role=match scope{crate::ChatScope::All=>"",crate::ChatScope::User=>"user",crate::ChatScope::Assistant=>"assistant"};
        history::valid_search(query,role).then(||Self{search:Some((query.to_owned(),role.to_owned())),..Self::first()})
    }
}
impl Snapshot{
    fn new(reply:Reply)->Self{
        use crate::{ChatMessage,ChatRole,Display,Markdown,Panel,Row};
        let mut display=Display::empty(Panel::Chat,0);
        let mut rows=Vec::with_capacity(reply.entries.len());
        // Row identities are page-local, not potentially sparse daemon sequences.
        for (index,m) in reply.entries.iter().enumerate(){
            let role=if m.role=="user"{ChatRole::User}else{ChatRole::Assistant};
            let chat=ChatMessage::new(role,&m.body).unwrap_or_else(|_|{
                // Bound native layout. Exact original remains in the verified reply.
                let mut source=String::new();let mut shortened=false;
                for c in m.body.chars(){
                    let part=if c.is_control()&&!matches!(c,'\n'|'\t'){c.escape_default().to_string()}else{c.to_string()};
                    if source.len()+part.len()>crate::MAX_LINE_BYTES{shortened=true;break;}
                    source.push_str(&part);
                }
                if shortened{source.push_str(" …");}
                ChatMessage{role,source,markdown:Markdown::SourceOnly}
            });
            rows.push(Row{index,text:format!("#{} · {} · {}",m.sequence,m.role,m.id),action:None,diff:None,diff_pair:None,terminal:None,chat:Some(chat),code:None,fold_action:None});
        }
        display.rows=std::sync::Arc::new(rows);display.has_more=reply.next.is_some();
        Self{reply,display,verified_sequence:None,previous:Vec::new(),search:None,selected:None,body_offset:0}
    }
    fn after_verified_receipt(&self,config:&Config,sequence:u64)->Option<PageQuery>{
        if !self.matches(config)||self.verified_sequence!=Some(sequence)||sequence==0||self.search.is_some()
            ||self.reply.after!=sequence.checked_sub(1)?||self.reply.entries.first()?.sequence!=sequence{return None;}
        Some(PageQuery{after:sequence,previous:vec![self.reply.after],search:None,open_match:None})
    }
    pub(crate) fn display(&self)->&crate::Display{&self.display}
    pub(crate) fn sequence(&self,index:usize)->Option<u64>{Some(self.reply.entries.get(index)?.sequence)}
    pub(crate) fn copy_original(&self,index:usize,expected:&str)->Option<String>{
        let row=self.display.rows.get(index)?;
        if row.index!=index||row.chat.as_ref()?.source!=expected{return None;}
        Some(self.reply.entries.get(index)?.body.clone())
    }
    pub(crate) fn search(&self,query:&str,scope:crate::ChatScope,generation:u64)->io::Result<crate::chat_review::ChatReview>{
        let rows=self.reply.entries.iter().enumerate().map(|(i,m)|(i,if m.role=="user"{crate::ChatRole::User}else{crate::ChatRole::Assistant},m.body.as_str()));
        crate::chat_review::ChatReview::scan_visible(rows,query,scope,generation)
    }
    pub(crate) fn selected_jsonl(&self,selection:&crate::chat_review::ChatSelection)->Option<String>{
        if selection.count()==0||selection.count()>self.reply.entries.len(){return None;}
        let mut out=String::new();let mut count=0;
        for (index,m) in self.reply.entries.iter().enumerate(){
            if !selection.contains(index){continue;}
            let record=serde_json::json!({"conversation_id":self.reply.chat,"sequence":m.sequence,"id":m.id,"role":m.role,"text":m.body,"created_ms":m.created_ms});
            let line=serde_json::to_string(&record).ok()?;
            if out.len().checked_add(line.len())?.checked_add(1)? as u64>crate::MAX_FILE_BYTES{return None;}
            out.push_str(&line);out.push('\n');count+=1;
        }
        (count==selection.count()).then_some(out)
    }
    pub(crate) fn page(&self,config:&Config,movement:PageMove)->Option<PageQuery>{
        if !self.matches(config){return None;}
        if matches!(movement,PageMove::OpenMatch){
            self.search.as_ref()?;
            let expected=self.reply.entries.get(self.selected?)?.clone();
            return Some(PageQuery{after:expected.sequence.checked_sub(1)?,previous:Vec::new(),search:None,open_match:Some(expected)});
        }
        let mut previous=self.previous.clone();
        let after=match movement{
            PageMove::First=>return Some(PageQuery::first()),
            PageMove::OpenMatch=>return None,
            PageMove::Previous=>previous.pop()?,
            PageMove::Refresh=>self.reply.after,
            PageMove::Next|PageMove::AfterLast=>{
                let cursor=match movement{
                    PageMove::Next=>self.reply.next?,
                    PageMove::AfterLast if self.search.is_none()&&self.reply.next.is_none()=>self.reply.entries.last()?.sequence,
                    _=>return None,
                };
                if cursor<=self.reply.after{return None;}
                if previous.len()==MAX_PAGE_CURSORS{previous.remove(0);}
                previous.push(self.reply.after);cursor
            }
        };
        Some(PageQuery{after,previous,search:self.search.clone(),open_match:None})
    }
    fn detail_target(&self,movement:DetailMove)->Option<(Option<usize>,usize)>{
        match movement{
            DetailMove::NextMessage=>{
                let i=self.selected.map_or(0,|i|i+1);
                self.reply.entries.get(i)?;Some((Some(i),0))
            }
            DetailMove::PreviousMessage=>Some((Some(self.selected?.checked_sub(1)?),0)),
            DetailMove::Close=>self.selected.map(|_|(None,0)),
            DetailMove::PreviousBody=>{
                Some((Some(self.selected?),self.body_offset.checked_sub(BODY_PAGE_CHARS)?))
            }
            DetailMove::NextBody=>{
                let index=self.selected?;
                let next=self.body_offset.checked_add(BODY_PAGE_CHARS)?;
                (next<self.reply.entries.get(index)?.body.chars().count()).then_some((Some(index),next))
            }
        }
    }
    pub(crate) fn can_detail(&self,movement:DetailMove)->bool{self.detail_target(movement).is_some()}
    pub(crate) fn detail(&mut self,movement:DetailMove)->bool{
        let Some((selected,offset))=self.detail_target(movement)else{return false;};
        self.selected=selected;self.body_offset=offset;true
    }
    pub(crate) fn matches(&self,config:&Config)->bool{self.reply.chat==config.chat.as_str()}
    pub(crate) fn next(&self,config:&Config)->Option<u64>{
        (self.reply.chat==config.chat.as_str()).then_some(self.reply.next).flatten()
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![format!("{}: {} · {}: {}",tr("Daemon conversation","Conversación del daemon"),self.reply.chat,tr("After sequence","Después de secuencia"),self.reply.after)];
        if let Some(seq)=self.verified_sequence{
            rows.push(format!("{}: #{seq}",tr("Exact saved message verified by daemon readback","Mensaje guardado exacto verificado mediante lectura del daemon")));
            if self.reply.after==seq{rows.push(tr("Messages saved after this receipt; no claim that a particular provider run produced them.","Mensajes guardados después de este recibo; no se atribuyen a una ejecución concreta del proveedor.").into());}
        }
        if let Some((query,role))=&self.search{
            rows.push(tr("Conversation search · bounded window (not a total)","Búsqueda en conversación · bloque acotado (no es el total)").into());
            rows.push(format!("{}: {} · {}: {}",tr("Query","Consulta"),query.escape_default(),tr("Role","Rol"),if role.is_empty(){tr("All","Todos")}else{role}));
            rows.push(tr("Next scans further; select a message detail and open match to see surrounding history. First page exits search.","Siguiente explora más; selecciona detalle y abre coincidencia para ver el historial próximo. Primera página sale de búsqueda.").into());
        }
        for m in &self.reply.entries{
            rows.push(format!("#{} · {} · {} · {} ms",m.sequence,m.id,m.role,m.created_ms));
            let mut text=String::new();let mut truncated=false;
            for c in m.body.chars(){let escaped=c.escape_default().to_string();if text.len()+escaped.len()>256{truncated=true;break;}text.push_str(&escaped);}
            if truncated{text.push_str(" …");}
            rows.push(text);
        }
        if self.reply.entries.is_empty(){rows.push(if self.search.is_some(){tr("No matches in this window","Sin coincidencias en este bloque")}else{tr("No messages after cursor","Sin mensajes después del cursor")}.into());}
        if let Some(index)=self.selected{
            if let Some(m)=self.reply.entries.get(index){
                let total=m.body.chars().count();
                let end=(self.body_offset+BODY_PAGE_CHARS).min(total);
                rows.push(format!("{} #{} · {}–{} / {}",tr("Full message detail (escaped)","Detalle completo del mensaje (escapado)"),m.sequence,self.body_offset+1,end,total));
                let mut row=String::new();
                for (i,c) in m.body.chars().skip(self.body_offset).take(BODY_PAGE_CHARS).enumerate(){
                    row.extend(c.escape_default());
                    if (i+1)%32==0{rows.push(std::mem::take(&mut row));}
                }
                if !row.is_empty(){rows.push(row);}
            }
        }
        if self.reply.next.is_none(){rows.push(if self.search.is_some(){tr("End of current search observation.","Fin de la observación de búsqueda actual.")}else{tr("End of this observation; refresh or check after last message explicitly.","Fin de esta observación; actualiza o consulta después del último mensaje explícitamente.")}.into());}
        rows.push(tr("Saved history from the explicit local-owner daemon; no provider send or generation.","Historial guardado del daemon de propietario local explícito; sin envío a proveedor ni generación.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn grant_observation_distinguishes_local_and_daemon_sets()->io::Result<()>{
        let ids=|raw:&str|history::parse_chat_grants(raw).map_err(|_|io::Error::other("grants"));
        let snapshot=GrantSnapshot{observed:ids("b,c")?,configured:ids("a,b")?,
            metadata:vec![history::GrantInfo{id:"b".into(),info:Some(history::ChatInfo{state:history::ChatState::Live as i32,title:Some("Example".into()),last_sequence:5})},
                history::GrantInfo{id:"c".into(),info:Some(history::ChatInfo{state:history::ChatState::Deleted as i32,..Default::default()})}]};
        let rows=snapshot.lines(Locale::En);
        assert!(rows.iter().any(|s|s=="b · configured tab"));
        assert!(rows.iter().any(|s|s=="c · not in local tabs"));
        assert!(rows.iter().any(|s|s=="a · not granted by current daemon"));
        assert!(rows.iter().any(|s|s=="Title: Example"));assert!(rows.iter().any(|s|s=="Observed state: Deleted"));
        assert!(rows.iter().any(|s|s=="Last sequence: 5"));
        assert_eq!(snapshot.tab_label(&ids("b")?[0],Locale::En),"Example · b (last observed)");
        assert!(snapshot.tab_label(&ids("c")?[0],Locale::En).contains("deleted"));
        assert!(snapshot.tab_label(&ids("a")?[0],Locale::En).contains("not in last grant list"));
        Ok(())
    }
    #[test]fn multi_chat_config_preserves_exact_target_and_rejects_shared_directory()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()];
        let (_,Some(mut c))=split_startup_args(args.clone())?else{panic!("config")};
        let first=c.request(3);assert_eq!(first.chat,"a");assert!(!c.can_switch(false));assert!(c.switch(true));
        assert_eq!(c.request(0).chat,"b");assert_eq!(first.chat,"a");assert!(!c.switch(true));assert!(c.switch(false));
        let mut bad=args;bad.extend(["--durable-outbox".into(),dir.path().as_os_str().to_owned()]);
        assert!(split_startup_args(bad).is_err());Ok(())
    }
    #[test]fn receipt_readback_requires_exact_scope_sequence_id_role_and_body(){
        let receipt=ReceiptRead{chat:"a".into(),id:"stable".into(),body:"hello".into(),sequence:9};
        let reply=Reply{chat:"a".into(),after:8,entries:vec![history::Entry{sequence:9,id:"stable".into(),role:"user".into(),body:"hello".into(),created_ms:1}],..Default::default()};
        let mut snapshot=Snapshot::new(reply);
        assert!(receipt.verify(&snapshot).is_ok());
        snapshot.reply.entries[0].body="different".into();assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.entries[0].body="hello".into();snapshot.reply.entries[0].role="assistant".into();assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.entries[0].role="user".into();snapshot.reply.entries[0].id="other".into();assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.entries[0].id="stable".into();snapshot.reply.entries[0].sequence=10;assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.entries[0].sequence=9;snapshot.reply.chat="b".into();assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.chat="a".into();snapshot.reply.after=0;assert!(receipt.verify(&snapshot).is_err());
        snapshot.reply.after=8;snapshot.reply.entries.clear();assert!(receipt.verify(&snapshot).is_err());
    }
    #[test]fn after_receipt_requires_verified_same_chat_and_preserves_return_cursor()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        let receipt=ReceiptRead{chat:"a".into(),id:"stable".into(),body:"hello".into(),sequence:9};
        let mut snapshot=Snapshot::new(Reply{chat:"a".into(),after:8,entries:vec![history::Entry{sequence:9,id:"stable".into(),role:"user".into(),body:"hello".into(),created_ms:1}],..Default::default()});
        assert!(snapshot.after_verified_receipt(&c,9).is_none());
        assert!(receipt.verify(&snapshot).is_ok());snapshot.verified_sequence=Some(9);
        let q=snapshot.after_verified_receipt(&c,9).expect("verified cursor");
        assert_eq!(q.after,9);assert_eq!(q.previous,vec![8]);assert!(q.search.is_none());
        assert!(snapshot.after_verified_receipt(&c,10).is_none());
        let other=c.for_chat(&c.chats()[1]).ok_or_else(||io::Error::other("chat"))?;
        assert!(snapshot.after_verified_receipt(&other,9).is_none());
        snapshot.reply.entries.clear();assert!(snapshot.after_verified_receipt(&c,9).is_none());Ok(())
    }
    #[test]fn history_page_moves_are_exact_and_message_detail_is_bounded()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        let reply=Reply{chat:"a".into(),after:4,next:Some(9),entries:vec![
            history::Entry{sequence:5,id:"first".into(),role:"assistant".into(),body:"é".repeat(129),created_ms:1},
            history::Entry{sequence:9,id:"second".into(),role:"user".into(),body:"second".into(),created_ms:1}],..Default::default()};
        let mut page=Snapshot::new(reply);page.previous=vec![0];
        let q=page.page(&c,PageMove::Next).ok_or_else(||io::Error::other("next"))?;assert_eq!(q.after,9);assert_eq!(q.previous,vec![0,4]);
        assert_eq!(page.page(&c,PageMove::Previous).map(|q|q.after),Some(0));
        assert_eq!(page.page(&c,PageMove::Refresh).map(|q|q.after),Some(4));
        assert!(page.page(&c,PageMove::AfterLast).is_none());
        assert!(page.detail(DetailMove::NextMessage));assert!(page.detail(DetailMove::NextBody));
        assert!(!page.can_detail(DetailMove::NextBody));assert!(page.lines(Locale::En).iter().any(|l|l.contains("129–129 / 129")));
        assert!(page.detail(DetailMove::PreviousBody));assert!(page.detail(DetailMove::NextMessage));assert!(!page.can_detail(DetailMove::NextMessage));
        assert!(page.detail(DetailMove::PreviousMessage));assert!(page.detail(DetailMove::Close));
        page.reply.next=None;assert_eq!(page.page(&c,PageMove::AfterLast).map(|q|q.after),Some(9));
        let other=c.for_chat(&c.chats()[1]).ok_or_else(||io::Error::other("chat"))?;
        assert!(page.page(&other,PageMove::Refresh).is_none());
        page.search=Some(("é".into(),"assistant".into()));page.selected=Some(0);page.reply.next=Some(9);
        let next=page.page(&c,PageMove::Next).ok_or_else(||io::Error::other("search next"))?;
        assert_eq!(next.search.as_ref().map(|(q,r)|(q.as_str(),r.as_str())),Some(("é","assistant")));
        let open=page.page(&c,PageMove::OpenMatch).ok_or_else(||io::Error::other("open"))?;
        assert!(open.search.is_none());assert_eq!(open.after,4);assert_eq!(open.open_match.as_ref().map(|m|m.id.as_str()),Some("first"));
        assert!(page.page(&other,PageMove::OpenMatch).is_none());Ok(())
    }
    #[test]fn native_transcript_projection_keeps_exact_original_and_bounded_display(){
        let body="é".repeat(4096);
        let reply=Reply{chat:"a".into(),entries:vec![
            history::Entry{sequence:42,id:"first".into(),role:"assistant".into(),body:"**Hello**".into(),created_ms:1},
            history::Entry{sequence:100,id:"second".into(),role:"user".into(),body:body.clone(),created_ms:2},
            history::Entry{sequence:101,id:"third".into(),role:"assistant".into(),body:"a\u{1b}b".into(),created_ms:3}],..Default::default()};
        let page=Snapshot::new(reply);
        assert_eq!(page.display().rows.len(),3);
        assert_eq!(page.sequence(0),Some(42));assert_eq!(page.sequence(1),Some(100));assert_eq!(page.sequence(3),None);
        assert!(matches!(page.display().rows[0].chat.as_ref().map(|m|&m.markdown),Some(crate::Markdown::Rendered(_))));
        let preview=page.display().rows[1].chat.as_ref().map(|m|m.source.as_str()).unwrap_or_default();
        assert!(preview.len()<body.len());assert_eq!(page.copy_original(1,preview),Some(body));
        assert!(page.copy_original(1,"stale").is_none());
        let mut selection=crate::chat_review::ChatSelection::default();
        assert!(selection.apply(crate::ChatSelectionCommand::SelectPage,&page.display().rows));
        let exported=page.selected_jsonl(&selection).expect("exact export");
        let records:Vec<serde_json::Value>=exported.lines().map(|line|serde_json::from_str(line).expect("JSONL")).collect();
        assert_eq!(records.len(),3);
        assert_eq!(records[1]["conversation_id"],"a");assert_eq!(records[1]["sequence"],100);
        assert_eq!(records[1]["id"],"second");assert_eq!(records[1]["text"],"é".repeat(4096));
        // Match beyond the bounded preview, but only within this accepted page.
        assert_eq!(page.search(&"é".repeat(32),crate::ChatScope::User,1).expect("search").ids,vec![1]);
        assert_eq!(page.search("Hello",crate::ChatScope::Assistant,2).expect("search").ids,vec![0]);
        assert!(page.search("Hello",crate::ChatScope::User,3).expect("search").ids.is_empty());
        assert!(page.search("",crate::ChatScope::All,4).is_err());
        let safe=page.display().rows[2].chat.as_ref().map(|m|m.source.as_str()).unwrap_or_default();
        assert!(!safe.contains('\u{1b}'));assert_eq!(page.copy_original(2,safe).as_deref(),Some("a\u{1b}b"));
    }
    #[test]fn catalog_adoption_retains_active_chat_and_rejects_stale_observation()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        let ids=|raw:&str|history::parse_chat_grants(raw).map_err(|_|io::Error::other("grants"));
        let observed=GrantSnapshot{observed:ids("c,a")?,configured:ids("a,b")?,metadata:vec![]};
        let next=c.adopt_catalog(&observed)?;
        assert_eq!(next.chat().as_str(),"a");assert_eq!(next.chats(),ids("c,a")?.as_slice());
        assert!(next.adopt_catalog(&observed).is_err());
        let revoked=GrantSnapshot{observed:ids("b,c")?,configured:ids("a,b")?,metadata:vec![]};
        assert!(c.adopt_catalog(&revoked).is_err());
        assert_eq!(c.chats(),ids("a,b")?.as_slice());Ok(())
    }
    #[test]fn history_client_escapes_payload_and_fences_cursor()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"chat".into()])?else{panic!("missing config")};
        let req=config.request(4);assert_eq!(req.operation,Operation::ReadPage as i32);assert_eq!(req.chat,"chat");assert!(req.body.is_empty());
        let reply=Reply{version:history::VERSION,operation:req.operation,code:Code::Ok as i32,chat:"chat".into(),after:4,next:Some(8),
            entries:vec![history::Entry{sequence:5,id:"m".into(),role:"user".into(),body:"a\n\u{202e}".into(),created_ms:1}],..Default::default()};
        let snapshot=Snapshot::new(reply);assert_eq!(snapshot.next(&config),Some(8));
        assert!(snapshot.lines(Locale::En).iter().all(|l|!l.contains('\u{202e}')));
        assert!(snapshot.lines(Locale::En).iter().any(|l|l.contains("\\n")));
        let other=Config{directory:dir.path().into(),chat:ConversationId::parse("other").map_err(|_|io::Error::other("id"))?,chats:vec![],journal:None};
        assert_eq!(snapshot.next(&other),None);Ok(())
    }
}

// Frozen draft remains in memory across navigation; explicitly opted-in confirmed
// requests also have an owner-private plaintext journal.
use crate::ComposerToken;
use std::sync::mpsc::{self,Receiver,TryRecvError};
struct Frozen{token:Option<ComposerToken>,request:Request}
enum Phase{Idle,Review(Frozen),Running(Frozen,Receiver<Result<u64,Failure>>),Uncertain(Frozen),Saved(Frozen,u64)}
pub(crate) struct Outbox{phase:Phase,last_saved:Option<ComposerToken>,durable:bool,encrypted:bool,journal_error:bool}
impl Default for Outbox{fn default()->Self{Self{phase:Phase::Idle,last_saved:None,durable:false,encrypted:false,journal_error:false}}}
impl Outbox{
    pub(crate) fn empty_for(config:&Config)->Self{
        Self{durable:config.journal.is_some(),encrypted:config.encrypted_journal(),..Self::default()}
    }
    pub(crate) fn recover(config:&Config)->io::Result<Self>{
        let mut out=Self::empty_for(config);
        if let Some(j)=&config.journal{if let Some(f)=j.recover(config)?{out.phase=Phase::Uncertain(f);}}
        Ok(out)
    }
    pub(crate) fn can_stage(&self,token:ComposerToken)->bool{matches!(self.phase,Phase::Idle)&&self.saved_revision()!=Some(token.revision)}
    pub(crate) fn stage(&mut self,config:&Config,token:ComposerToken,body:&str)->bool{
        if !self.can_stage(token)||body.trim().is_empty()||body.len()>crate::MAX_DRAFT_BYTES{return false;}
        let mut random=[0u8;16];if getrandom::fill(&mut random).is_err(){return false;}
        let id=format!("ui-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>());
        let Ok(request)=config.append_request(&id,body)else{return false;};
        self.phase=Phase::Review(Frozen{token:Some(token),request});true
    }
    pub(crate) fn idle(&self)->bool{matches!(self.phase,Phase::Idle)}
    pub(crate) fn pending_label(&self,l:Locale)->Option<&'static str>{
        let (en,es)=match &self.phase{
            Phase::Idle=>return None,
            Phase::Review(_)=>("review","revisión"),
            Phase::Running(..)=>("saving / check result","guardando / consultar resultado"),
            Phase::Uncertain(_)=>("outcome unknown","resultado incierto"),
            Phase::Saved(..)=>("receipt to acknowledge","recibo pendiente de reconocer"),
        };
        Some(if l==Locale::Es{es}else{en})
    }
    // The caller has already fenced pending operations and changed composer generation.
    // Keep durability enabled across target changes; clear only the old token.
    pub(crate) fn reset_idle_target(&mut self){
        if self.idle(){self.last_saved=None;self.journal_error=false;}
    }
    pub(crate) fn saved_revision(&self)->Option<u64>{self.last_saved.map(|t|t.revision)}
    pub(crate) fn restore_saved_revision(&mut self,generation:u64,revision:Option<u64>){
        if self.idle(){self.last_saved=revision.map(|revision|ComposerToken{chat_generation:generation,revision});}
    }
    pub(crate) fn reviewing(&self)->bool{matches!(self.phase,Phase::Review(_))}
    pub(crate) fn uncertain(&self)->bool{matches!(self.phase,Phase::Uncertain(_))}
    pub(crate) fn running(&self)->bool{matches!(self.phase,Phase::Running(..))}
    pub(crate) fn saved(&self)->bool{matches!(self.phase,Phase::Saved(..))}
    #[cfg(test)]
    pub(crate) fn test_running(chat:&str)->(Self,mpsc::SyncSender<Result<u64,Failure>>){
        let(tx,rx)=mpsc::sync_channel(1);
        let frozen=Frozen{token:None,request:Request{version:history::VERSION,operation:Operation::AppendUser as i32,
            chat:chat.into(),message_id:"ui-test".into(),body:"frozen".into(),..Default::default()}};
        (Self{phase:Phase::Running(frozen,rx),..Self::default()},tx)
    }
    #[cfg(feature="diagnostic-ipc")]
    pub(crate) fn receipt(&self,config:&Config)->Option<crate::codex_runtime_view::SavedReceipt>{
        // Only a committed, still-unacknowledged append receipt can propose
        // text. The runtime owner independently reviews the exact saved ID.
        let Phase::Saved(f,seq)=&self.phase else{return None;};
        (f.request.chat==config.chat.as_str()&&*seq>0).then(||crate::codex_runtime_view::SavedReceipt{
            dir:config.directory.clone(),conversation:f.request.chat.clone(),message:f.request.message_id.clone(),sequence:*seq})
    }
    pub(crate) fn receipt_read(&self)->Option<ReceiptRead>{
        let Phase::Saved(f,sequence)=&self.phase else{return None;};
        Some(ReceiptRead{chat:f.request.chat.clone(),id:f.request.message_id.clone(),body:f.request.body.clone(),sequence:*sequence})
    }
    pub(crate) fn discard_review(&mut self)->bool{
        if !self.reviewing(){return false;}self.phase=Phase::Idle;self.journal_error=false;true
    }
    pub(crate) fn acknowledge(&mut self,config:&Config)->bool{
        let Phase::Saved(f,_) = &self.phase else{return false;};
        if f.request.chat!=config.chat().as_str(){return false;}
        if let Some(j)=&config.journal{if j.acknowledge(&f.request).is_err(){self.journal_error=true;return false;}}
        self.last_saved=f.token;self.phase=Phase::Idle;self.journal_error=false;true
    }
    pub(crate) fn start(&mut self,config:&Config,retry:bool)->bool{
        if if retry{!self.uncertain()}else{!self.reviewing()}{return false;}
        let old=std::mem::replace(&mut self.phase,Phase::Idle);
        let frozen=match old{Phase::Review(f)|Phase::Uncertain(f)=>f,_=>return false};
        if frozen.request.chat!=config.chat().as_str(){
            self.phase=if retry{Phase::Uncertain(frozen)}else{Phase::Review(frozen)};return false;
        }
        if let Some(j)=&config.journal{
            if j.persist(&frozen.request).is_err(){
                // It may already be durable (e.g. directory fsync failed).
                // Never discard or change the request after attempting persistence.
                self.phase=Phase::Uncertain(frozen);self.journal_error=true;return true;
            }
        }
        self.journal_error=false;
        let request=frozen.request.clone();let config=config.clone();let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-history-save".into()).spawn(move||{let _=tx.send(config.append(request));});
        self.phase=if worker.is_ok(){Phase::Running(frozen,rx)}else if retry||self.durable{Phase::Uncertain(frozen)}else{Phase::Review(frozen)};
        worker.is_ok()||self.durable
    }
    pub(crate) fn poll(&mut self)->bool{
        let Phase::Running(_,rx)=&self.phase else{return false;};
        let result=match rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return false,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        let Phase::Running(f,_) = std::mem::replace(&mut self.phase,Phase::Idle) else{return false;};
        self.phase=match result{Ok(seq) if seq>0=>Phase::Saved(f,seq),_=>Phase::Uncertain(f)};true
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let (f,status)=match &self.phase{
            Phase::Idle=>return if self.encrypted{vec![tr("Encrypted durable local outbox enabled.","Buzón local durable cifrado activo.").into()]}else if self.durable{vec![tr("Durable local outbox enabled; confirmed text stored unencrypted in the selected private directory.","Buzón local durable activo; texto confirmado guardado sin cifrar en la carpeta privada seleccionada.").into()]}else{vec![]},
            Phase::Review(f)=>(f,tr("Review frozen text before saving (not sending to model)","Revisa el texto fijado antes de guardar (sin enviar al modelo)")),
            Phase::Running(f,..)=>(f,tr("Saving; navigation does not cancel the write","Guardando; navegar no cancela la escritura")),
            Phase::Uncertain(f)=>(f,tr("Outcome unknown; retry uses the exact same ID and body. Do not create a new message.","Resultado incierto; reintentar usa el mismo ID y texto. No crear otro mensaje.")),
            Phase::Saved(f,_) =>(f,tr("Durable receipt received; no model invoked","Recibo persistente recibido; no se invocó al modelo")),
        };
        let mut rows=vec![status.into(),format!("{}: {} · {} · {} B",tr("Destination","Destino"),f.request.chat,f.request.message_id,f.request.body.len())];
        if let Phase::Saved(_,seq)=&self.phase{rows.push(format!("{}: {seq}",tr("Saved sequence","Secuencia guardada")));}
        // Exact escaped text, bounded by the composer. Never interpreted as Markdown.
        rows.push(f.request.body.chars().flat_map(char::escape_default).collect());
        if self.encrypted{rows.push(tr("Confirmed requests are stored with authenticated encryption; retry is manual after restart.","Las solicitudes confirmadas se guardan con cifrado autenticado; reintento manual tras reiniciar.").into());}
        else if self.durable{rows.push(tr("Confirmed requests are journaled locally without encryption; retry is manual after restart.","Las solicitudes confirmadas se guardan localmente sin cifrar; reintento manual tras reiniciar.").into());}
        else if self.uncertain(){rows.push(tr("Pending request is held only in this process; closing loses retry state.","La solicitud pendiente se conserva solo en este proceso; cerrar pierde el estado de reintento.").into());}
        if self.journal_error{rows.push(tr("Journal operation failed; no new message can be staged until resolved.","Falló la operación del journal; no se puede preparar otro mensaje hasta resolverlo.").into());}
        rows
    }
}
#[cfg(test)]
mod outbox_tests{
    use super::*;
    #[test]fn frozen_outbox_preserves_identity_and_refuses_uncertain_discard()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let config=Config{directory:dir.path().into(),chat:ConversationId::parse("chat").map_err(|_|io::Error::other("chat"))?,chats:vec![],journal:None};
        let token=ComposerToken{chat_generation:1,revision:2};let mut o=Outbox::default();
        assert!(o.stage(&config,token,"original"));
        let Phase::Review(f)=&o.phase else{panic!("review")};
        let req=f.request.clone();assert_eq!(req.body,"original");assert_eq!(req.chat,"chat");
        assert!(!o.stage(&config,token,"changed"));
        let Phase::Review(f)=std::mem::replace(&mut o.phase,Phase::Idle) else{panic!("review")};
        o.phase=Phase::Uncertain(f);
        assert!(!o.discard_review());assert!(!o.can_stage(token));
        let Phase::Uncertain(f)=std::mem::replace(&mut o.phase,Phase::Idle) else{panic!("uncertain")};
        assert_eq!(f.request,req);
        let (tx,rx)=mpsc::sync_channel(1);tx.send(Ok(7)).map_err(|_|io::Error::other("channel"))?;
        o.phase=Phase::Running(f,rx);assert!(o.poll());assert!(o.saved());assert!(o.acknowledge(&config));
        assert!(!o.can_stage(token));assert!(o.can_stage(ComposerToken{chat_generation:1,revision:3}));
        let saved=o.saved_revision();o.reset_idle_target();
        assert!(o.can_stage(token));o.restore_saved_revision(4,saved);
        assert!(!o.can_stage(ComposerToken{chat_generation:4,revision:2}));
        assert!(!o.can_stage(ComposerToken{chat_generation:5,revision:2})); // refresh, same composer
        assert!(o.can_stage(ComposerToken{chat_generation:4,revision:3}));Ok(())
    }
}
