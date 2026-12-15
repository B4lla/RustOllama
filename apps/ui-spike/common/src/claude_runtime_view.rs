//! Shared native Providers view. Stop proposals are inert until independently confirmed; no login or
//! invented usage. The frontend schedules Request::run off its UI thread.
use crate::Locale;
use ai_ipc::{claude_runtime::{ClientSnapshot,Presentation},control::ControlError,linux::ClaudeRuntimeClient};
use std::{path::{Path,PathBuf},time::{Duration,Instant},ffi::OsString,io};
use ai_ipc::claude_runtime::{self as wire,Operation,Reply,Code,Stage};
const MAX_TARGETS:usize=16;
const MAX_CATALOG_PAGES:usize=64;
pub(crate) type Target=(PathBuf,String,String);
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct ChatMapping{history_dir:PathBuf,chat:String}
pub(crate) type StartupTarget=(Target,Option<ChatMapping>);
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Vec<StartupTarget>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--claude-runtime"||a=="--claude-runtimes"||a=="--claude-chat-runtimes").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,Vec::new()));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"final --claude-runtime DIR SESSION ACCOUNT, --claude-runtimes DIR SESSION ACCOUNT [...] or --claude-chat-runtimes DIR SESSION ACCOUNT HISTORY_DIR CHAT [...]");
    let i=positions[0];
    if positions.len()!=1||i==0{return Err(invalid());}
    let tail=args.split_off(i);
    let count=tail.len()-1;
    let mapped=tail[0]=="--claude-chat-runtimes";let width=if mapped{5}else{3};
    if count==0||count%width!=0||count/width>MAX_TARGETS||(tail[0]=="--claude-runtime"&&count!=3){return Err(invalid());}
    let mut targets:Vec<StartupTarget>=Vec::new();
    for row in tail[1..].chunks_exact(width){
        let dir=PathBuf::from(&row[0]);
        let session=row[1].to_str().ok_or_else(invalid)?.to_owned();
        let account=row[2].to_str().ok_or_else(invalid)?.to_owned();
        if !dir.is_absolute()||ClientSnapshot::new(session.clone(),account.clone()).is_err()
            ||targets.iter().any(|((d,s,a),_)|d==&dir||(s==&session&&a==&account)){return Err(invalid());}
        let mapping=if mapped{
            let history_dir=PathBuf::from(&row[3]);let chat=row[4].to_str().ok_or_else(invalid)?.to_owned();
            if !history_dir.is_absolute()||ai_domain::ConversationId::parse(&chat).is_err(){return Err(invalid());}
            Some(ChatMapping{history_dir,chat})
        }else{None};
        targets.push(((dir,session,account),mapping));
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
struct Selection{dir:PathBuf,session:String,account:String,mapping:Option<ChatMapping>}
impl Selection{
    fn accepts_conversation(&self,chat:&str)->bool{self.mapping.as_ref().is_none_or(|m|m.chat==chat)}
    fn accepts(&self,p:&Presentation)->bool{self.session==p.session&&self.account==p.account&&self.accepts_conversation(&p.conversation)}
}
#[derive(Clone)]
struct StopReview{revision:u64,withdraw:bool,deadline:Instant,conversation:String}
#[derive(Default)]
pub struct View{selection:Option<Selection>,targets:Vec<Selection>,active:usize,selection_revision:u64,generation:u64,busy:bool,
    snapshot:Option<(Presentation,Instant)>,catalog:Option<(wire::CatalogReply,Instant)>,cursors:Vec<String>,catalog_focus:usize,failed:bool,wake:Option<u64>,stop:Option<StopReview>,uncertain_stop:bool,inflight_stop:bool,observed_pending:Vec<(usize,String,u64,i32)>}
pub struct Request{generation:u64,selection:Selection,after:Option<String>,stop:Option<StopReview>,include_catalog:bool}
pub struct Completion{generation:u64,result:Result<(Presentation,Instant),ControlError>,catalog:Option<(wire::CatalogReply,Instant)>,intent:bool}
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
        let generation=self.generation;let intent=self.stop.is_some();
        let (result,catalog)=match tokio::runtime::Builder::new_current_thread().enable_all().build(){
            Ok(rt)=>rt.block_on(async{
                let catalog=if intent||!self.include_catalog{None}else{self.read_catalog().await.ok()};
                (self.read_local().await,catalog)
            }),Err(_)=>(Err(ControlError::Invalid),None),
        };
        Completion{generation,result,catalog,intent}
    }
    async fn read_catalog(&self)->Result<(wire::CatalogReply,Instant),ControlError>{
        let q=wire::CatalogRequest{version:wire::VERSION,sequence:1,session:self.selection.session.clone(),
            account:self.selection.account.clone(),epoch:1,after:self.after.clone(),limit:wire::CATALOG_LIMIT};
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
            account:self.selection.account.clone(),epoch:1,operation:Operation::Status as i32,revision:0,
            conversation:self.stop.as_ref().map(|s|s.conversation.clone()).or_else(||self.selection.mapping.as_ref().map(|m|m.chat.clone())).unwrap_or_default()};
        let anchor=Instant::now();
        let r=ai_ipc::linux::claude_runtime_request(&self.selection.dir,q.clone()).await?;
        wire::validate_exchange(&q,&r)?;
        if r.code!=Code::Ok as i32||!self.selection.accepts_conversation(&r.conversation){return Err(ControlError::Invalid);}
        let mut deadline=relative_deadline(anchor,&r)?;
        if let Some(StopReview{revision,withdraw,deadline:original,conversation})=self.stop{
            if r.conversation!=conversation||r.revision!=revision||if withdraw{!r.stop_pending}else{!r.can_stop}{return Err(ControlError::Invalid);}
            deadline=deadline.min(original);
            let ttl=deadline.checked_duration_since(Instant::now()).filter(|v|!v.is_zero()).ok_or(ControlError::Timeout)?;
            let op=if withdraw{Operation::WithdrawStop}else{Operation::ProposeStop};
            let request=wire::Request{sequence:2,operation:op as i32,revision,conversation,..q};
            let reply=tokio::time::timeout(ttl,ai_ipc::linux::claude_runtime_request(&self.selection.dir,request.clone())).await.map_err(|_|ControlError::Timeout)??;
            wire::validate_exchange(&request,&reply)?;
            if reply.code!=Code::Ok as i32||reply.conversation!=r.conversation{return Err(ControlError::Unavailable);}
            deadline=deadline.min(relative_deadline(anchor,&reply)?);
            if Instant::now()>=deadline{return Err(ControlError::Timeout);}
            return Ok((Presentation{session:reply.session,account:reply.account,conversation:reply.conversation,revision:reply.revision,
                stage:Stage::try_from(reply.stage).map_err(|_|ControlError::Invalid)?,expires_ms:reply.expires_ms,
                stopping:reply.stopping,recovery_required:reply.recovery_required,can_reselect:reply.can_reselect,
                can_stop:reply.can_stop,stop_pending:reply.stop_pending,observation:None},deadline));
        }
        let mut observation=None;
        if r.observation_available&&!r.stopping{
            let read=wire::Request{sequence:2,operation:Operation::ReadObservation as i32,revision:r.revision,conversation:r.conversation.clone(),..q};
            let anchor=Instant::now();
            let reply=ai_ipc::linux::claude_runtime_request(&self.selection.dir,read.clone()).await?;
            wire::validate_exchange(&read,&reply)?;
            if reply.code!=Code::Ok as i32||reply.stage!=r.stage||reply.stopping!=r.stopping
                ||reply.recovery_required!=r.recovery_required||reply.can_reselect!=r.can_reselect
                ||reply.can_stop!=r.can_stop||reply.stop_pending!=r.stop_pending
                ||reply.observed_ms<r.observed_ms||reply.conversation!=r.conversation{return Err(ControlError::Invalid);}
            deadline=deadline.min(relative_deadline(anchor,&reply)?);
            observation=reply.observation;
        }
        if Instant::now()>=deadline{return Err(ControlError::Invalid);}
        Ok((Presentation{session:r.session,account:r.account,conversation:r.conversation,revision:r.revision,
            stage:Stage::try_from(r.stage).map_err(|_|ControlError::Invalid)?,expires_ms:r.expires_ms,
            stopping:r.stopping,recovery_required:r.recovery_required,can_reselect:r.can_reselect,
            can_stop:r.can_stop,stop_pending:r.stop_pending,observation},deadline))
    }
    /// Run on a worker, with the authenticated daemon's clock domain.
    pub async fn run(self,mut clock:impl FnMut()->u64)->Completion{
        let intent=self.stop.is_some();
        if self.selection.mapping.is_some(){
            let generation=self.generation;
            return Completion{generation,result:self.read_local().await,catalog:None,intent};
        }
        let result=async{
            if intent{return Err(ControlError::Invalid);}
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
        Completion{generation:self.generation,result,catalog:None,intent}
    }
}
impl View{
    pub fn configured(&self)->bool{self.selection.is_some()}
    pub(crate) fn close_state(&self)->Option<crate::RuntimeCloseState>{
        crate::RuntimeCloseState::new(&self.observed_pending,
            self.stop.as_ref().map(|_|(self.active,self.generation)),
            self.inflight_stop.then_some((self.active,self.generation)),self.uncertain_stop)
    }
    fn remember_pending(&mut self,v:&Presentation){
        if let Some(i)=self.observed_pending.iter().position(|(index,_,_,_)|*index==self.active){
            let (_,conversation,revision,_)=&self.observed_pending[i];
            if conversation!=&v.conversation{
                self.uncertain_stop=true;self.observed_pending.remove(i);
            }else if v.revision<*revision{return;}
            else if !v.stop_pending{self.observed_pending.remove(i);return;}
            else{self.observed_pending[i]=(self.active,v.conversation.clone(),v.revision,1);return;}
        }
        if v.stop_pending{self.observed_pending.push((self.active,v.conversation.clone(),v.revision,1));}
    }
    pub(crate) fn matches_chat(&self,dir:&Path,chat:&str)->bool{
        self.selection.as_ref().and_then(|s|s.mapping.as_ref())
            .is_some_and(|m|m.history_dir==dir&&m.chat==chat)
    }
    fn chat_target(&self,dir:&Path,chat:&str)->Option<usize>{
        if !self.ready()||self.stop.is_some()||self.selection_revision==u64::MAX{return None;}
        let mut matches=self.targets.iter().enumerate().filter(|(_,t)|t.mapping.as_ref()
            .is_some_and(|m|m.history_dir==dir&&m.chat==chat));
        let (index,_)=matches.next()?;
        if index==self.active||matches.next().is_some(){return None;}
        Some(index)
    }
    pub(crate) fn chat_target_control(&self,dir:&Path,chat:&str,chat_generation:u64)->Option<crate::ControlSpec>{
        let index=self.chat_target(dir,chat)?;
        Some(crate::ControlSpec{id:"claude-chat-target",label:crate::Text::ClaudeOpenChatTarget,selected:false,
            action:Some(crate::Action::ClaudeChatTarget{generation:self.generation,chat_generation,index})})
    }
    pub(crate) fn open_chat_target(&mut self,dir:&Path,chat:&str,generation:u64,index:usize)->bool{
        if generation!=self.generation||self.chat_target(dir,chat)!=Some(index){return false;}
        let Some(selection)=self.targets.get(index).cloned()else{return false;};
        self.activate(index,selection)
    }
    pub(crate) fn chat_controls(&self)->Vec<crate::ControlSpec>{
        self.controls().into_iter().filter(|c|matches!(c.id,"claude-stop"|"claude-withdraw-stop")).collect()
    }
    /// Retire in-flight results and timer callbacks without changing selection.
    pub fn suspend(&mut self){
        self.uncertain_stop|=self.inflight_stop;self.inflight_stop=false;
        self.snapshot=None;self.catalog=None;self.cursors.clear();self.catalog_focus=0;self.busy=false;self.failed=false;self.wake=None;self.stop=None;
        self.generation=self.generation.saturating_add(1);
    }
    pub fn disconnect(&mut self){self.suspend();self.uncertain_stop|=!self.observed_pending.is_empty();self.observed_pending.clear();self.selection=None;self.targets.clear();self.active=0;self.selection_revision=self.selection_revision.saturating_add(1);}
    pub fn select(&mut self,dir:&Path,session:String,account:String)->Result<(),ControlError>{
        self.configure(vec![(dir.to_path_buf(),session,account)])
    }
    /// Explicit allowlist of independently hosted diagnostic targets.
    /// This is not a discovered provider account catalog or a login grant.
    pub fn configure(&mut self,targets:Vec<Target>)->Result<(),ControlError>{
        self.configure_startup(targets.into_iter().map(|t|(t,None)).collect())
    }
    pub(crate) fn configure_startup(&mut self,targets:Vec<StartupTarget>)->Result<(),ControlError>{
        self.disconnect();
        if targets.is_empty()||targets.len()>MAX_TARGETS||self.generation==u64::MAX
            ||self.selection_revision==u64::MAX{return Err(ControlError::Invalid);}
        let mut checked:Vec<Selection>=Vec::new();
        for ((dir,session,account),mapping) in targets{
            ClientSnapshot::new(session.clone(),account.clone())?;
            if !dir.is_absolute()||checked.iter().any(|s|s.dir==dir||(s.session==session&&s.account==account)){
                return Err(ControlError::Invalid);
            }
            if mapping.as_ref().is_some_and(|m|!m.history_dir.is_absolute()||ai_domain::ConversationId::parse(&m.chat).is_err()){return Err(ControlError::Invalid);}
            checked.push(Selection{dir,session,account,mapping});
        }
        self.selection=checked.first().cloned();self.targets=checked;Ok(())
    }
    pub fn switch(&mut self,revision:u64,next:bool)->bool{
        if self.selection_revision!=revision||self.selection_revision==u64::MAX||self.generation==u64::MAX{return false;}
        let Some(index)=self.target_index(next)else{return false;};
        let Some(selection)=self.targets.get(index).cloned()else{return false;};
        self.activate(index,selection)
    }
    fn activate(&mut self,index:usize,selection:Selection)->bool{
        if index==self.active||self.selection_revision==u64::MAX||self.generation==u64::MAX{return false;}
        self.suspend();self.active=index;self.selection=Some(selection);
        self.selection_revision+=1;true
    }
    fn current_catalog(&self)->Option<&wire::CatalogReply>{
        if self.busy||self.presentation().is_none(){return None;}
        self.catalog.as_ref().filter(|(page,end)|Instant::now()<*end
            &&page.after.as_ref()==self.cursors.last()).map(|(page,_)|page)
    }
    pub fn catalog_page(&mut self,generation:u64,next:bool)->bool{
        if generation!=self.generation||!self.ready(){return false;}
        if next{
            let Some(cursor)=self.current_catalog().and_then(|p|p.next.clone())else{return false;};
            if self.cursors.len()+1>=MAX_CATALOG_PAGES||self.cursors.contains(&cursor){return false;}
            self.cursors.push(cursor);
        }else if self.cursors.pop().is_none(){return false;}
        self.snapshot=None;self.catalog=None;self.catalog_focus=0;self.wake=None;true
    }
    fn focus_index(&self,next:bool)->Option<usize>{
        let len=self.current_catalog()?.accounts.len();
        if next{self.catalog_focus.checked_add(1).filter(|i|*i<len)}
        else{self.catalog_focus.checked_sub(1).filter(|i|*i<len)}
    }
    pub fn focus_account(&mut self,generation:u64,index:usize,next:bool)->bool{
        if generation!=self.generation||index!=self.catalog_focus{return false;}
        let Some(index)=self.focus_index(next)else{return false;};
        self.catalog_focus=index;true
    }
    fn matching_target(&self)->Option<usize>{
        let row=self.current_catalog()?.accounts.get(self.catalog_focus)?;
        if row.revoked||!row.subscription||row.epoch!=1{return None;}
        let mut matches=self.targets.iter().enumerate().filter(|(_,t)|t.account==row.account);
        let (index,_)=matches.next()?;
        if matches.next().is_some()||index==self.active{return None;}
        Some(index)
    }
    /// Explicit diagnostic navigation only. The destination independently
    /// checks its own live account/session, never trusts the catalog row.
    pub fn open_account(&mut self,generation:u64,index:usize)->bool{
        if generation!=self.generation||index!=self.catalog_focus{return false;}
        let Some(target)=self.matching_target()else{return false;};
        let Some(selection)=self.targets.get(target).cloned()else{return false;};
        self.activate(target,selection)
    }
    pub(crate) fn inventory_target(&self,dir:&Path,row:&ai_ipc::product_credentials::Account)->Option<usize>{
        if !self.ready()||self.stop.is_some()||self.selection_revision==u64::MAX||row.provider!="claude"||row.billing!="subscription"||row.epoch!=1||row.revoked_ms.is_some(){return None;}
        let mut matches=self.targets.iter().enumerate().filter(|(_,t)|t.dir==dir&&t.account==row.id);
        let (index,_)=matches.next()?;
        if matches.next().is_some()||index==self.active{return None;}
        Some(index)
    }
    pub(crate) fn open_inventory_account(&mut self,dir:&Path,row:&ai_ipc::product_credentials::Account)->bool{
        let Some(index)=self.inventory_target(dir,row)else{return false;};
        let Some(selection)=self.targets.get(index).cloned()else{return false;};
        self.activate(index,selection)
    }
    fn target_index(&self,next:bool)->Option<usize>{
        if next{self.active.checked_add(1).filter(|i|*i<self.targets.len())}else{self.active.checked_sub(1)}
    }
    pub fn controls(&self)->Vec<crate::ControlSpec>{
        if !self.configured(){return Vec::new();}
        use crate::{Action,ControlSpec,Text};
        let mut controls=Vec::new();
        if self.targets.len()>1{
            controls.extend([("claude-target-prev",Text::ClaudePreviousTarget,false),("claude-target-next",Text::ClaudeNextTarget,true)]
                .into_iter().map(|(id,label,next)|ControlSpec{id,label,selected:false,
                    action:self.target_index(next).filter(|_|self.selection_revision<u64::MAX&&self.generation<u64::MAX)
                        .map(|_|Action::ClaudeTarget{revision:self.selection_revision,next})}));
        }
        let generation=self.generation;
        for (id,label,next) in [("claude-page-prev",Text::ClaudePreviousPage,false),("claude-page-next",Text::ClaudeNextPage,true)]{
            let allowed=self.ready()&&if next{self.cursors.len()+1<MAX_CATALOG_PAGES
                &&self.current_catalog().and_then(|p|p.next.as_ref()).is_some_and(|c|!self.cursors.contains(c))}
                else{!self.cursors.is_empty()};
            controls.push(ControlSpec{id,label,selected:false,action:allowed.then_some(Action::ClaudeCatalogPage{generation,next})});
        }
        for (id,label,next) in [("claude-row-prev",Text::ClaudePreviousAccount,false),("claude-row-next",Text::ClaudeNextAccount,true)]{
            controls.push(ControlSpec{id,label,selected:false,action:self.focus_index(next)
                .map(|_|Action::ClaudeCatalogFocus{generation,index:self.catalog_focus,next})});
        }
        controls.push(ControlSpec{id:"claude-row-open",label:Text::ClaudeOpenTarget,selected:false,
            action:self.matching_target().filter(|_|self.selection_revision<u64::MAX&&self.generation<u64::MAX)
                .map(|_|Action::ClaudeCatalogOpen{generation,index:self.catalog_focus})});
        for (id,label,withdraw) in [("claude-stop",Text::ClaudeProposeStop,false),("claude-withdraw-stop",Text::ClaudeWithdrawStop,true)]{
            let enabled=self.ready()&&self.presentation().is_some_and(|v|if withdraw{v.stop_pending}else{v.can_stop});
            controls.push(ControlSpec{id,label,selected:false,action:enabled.then_some(Action::ClaudeStop{generation,withdraw})});
        }
        controls
    }
    pub fn stop_intent(&mut self,generation:u64,withdraw:bool)->bool{
        if generation!=self.generation||!self.ready()||self.stop.is_some(){return false;}
        let Some((v,end))=self.snapshot.as_ref().filter(|(_,end)|Instant::now()<*end)else{return false;};
        if if withdraw{!v.stop_pending}else{!v.can_stop}{return false;}
        if !self.selection.as_ref().is_some_and(|s|s.accepts(v)){return false;}
        self.stop=Some(StopReview{revision:v.revision,withdraw,deadline:*end,conversation:v.conversation.clone()});self.wake=None;true
    }
    pub fn begin(&mut self)->Option<Request>{self.begin_scoped(true)}
    pub(crate) fn begin_scoped(&mut self,include_catalog:bool)->Option<Request>{
        if self.busy{return None;}
        let selection=self.selection.clone()?;
        if !include_catalog&&selection.mapping.is_none(){return None;}
        self.generation=self.generation.checked_add(1)?;
        self.busy=true;self.failed=false;self.wake=None;self.snapshot=None;self.catalog=None;
        let stop=self.stop.take();self.inflight_stop=stop.is_some();
        Some(Request{generation:self.generation,selection,after:if include_catalog{self.cursors.last().cloned()}else{None},stop,include_catalog})
    }
    pub fn complete(&mut self,c:Completion)->bool{
        if !self.busy||c.generation!=self.generation{return false;}
        self.busy=false;self.inflight_stop=false;
        self.catalog=None;
        match c.result{
            Ok((v,deadline)) if Instant::now()<deadline
                &&self.selection.as_ref().is_some_and(|s|s.accepts(&v))
                &&self.snapshot.as_ref().is_none_or(|(old,_)|old.revision<=v.revision)=>{
                self.catalog=c.catalog.filter(|(page,end)|Instant::now()<*end
                    &&page.session==v.session&&page.account==v.account&&page.after.as_ref()==self.cursors.last()&&!v.stopping);
                self.catalog_focus=0;
                self.remember_pending(&v);
                self.snapshot=Some((v,deadline));self.failed=false;
                // A later successful intent does not resolve an earlier ambiguous effect.
            }
            _=>{self.snapshot=None;self.failed=true;self.uncertain_stop|=c.intent;}
        }
        true
    }
    pub fn start_failed(&mut self,generation:u64){if self.busy&&generation==self.generation{self.snapshot=None;self.busy=false;self.failed=true;self.inflight_stop=false;}}
    pub fn ready(&self)->bool{self.configured()&&!self.busy&&self.generation<u64::MAX}
    pub fn arm(&mut self)->Option<Wake>{
        if !self.ready()||self.wake.is_some(){return None;}
        let delay=if self.failed{FAILURE_BACKOFF}else{
            let now=Instant::now();
            let status=self.snapshot.as_ref().map_or(REFRESH_INTERVAL,|(_,end)|
                end.saturating_duration_since(now).min(REFRESH_INTERVAL));
            self.catalog.as_ref().map_or(status,|(_,end)|status.min(end.saturating_duration_since(now)))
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
        self.snapshot.as_ref().filter(|(v,end)|Instant::now()<*end&&self.selection.as_ref().is_some_and(|s|s.accepts(v))).map(|(v,_)|v)
    }
    pub fn lines(&self,locale:Locale)->Vec<String>{self.scoped_lines(locale,true)}
    pub(crate) fn chat_lines(&self,locale:Locale)->Vec<String>{self.scoped_lines(locale,false)}
    fn scoped_lines(&self,locale:Locale,include_catalog:bool)->Vec<String>{
        let Some(s)=self.selection.as_ref()else{return Vec::new();};
        let tr=|en:&str,es:&str|if locale==Locale::Es{es.to_owned()}else{en.to_owned()};
        let mut lines=vec![format!("Claude · {} · {}",s.account,s.session)];
        lines.push(format!("{} {}/{}",tr("Configured target","Destino configurado"),self.active+1,self.targets.len()));
        if include_catalog&&self.targets.len()>1{
            lines.extend(self.targets.iter().enumerate().map(|(i,t)|
                format!("{} {} · {}",if i==self.active{"●"}else{"○"},t.account,t.session)));
        }
        if self.uncertain_stop{lines.push(tr("Prior stop intent uncertain; no automatic replay","Intención de parada anterior incierta; sin reintento automático"));}
        if self.busy{lines.push(tr("Refreshing…","Actualizando…"));}
        let Some(v)=self.presentation()else{
            if let Some(m)=&s.mapping{lines.push(format!("{}: {}",tr("Awaiting daemon confirmation of conversation","Esperando confirmación del daemon de conversación"),m.chat));}
            lines.push(if self.failed{tr("Connection unavailable or conversation not verified","Conexión no disponible o conversación sin verificar")}else{tr("No current snapshot","Sin datos vigentes")});
            return lines;
        };
        if !v.conversation.is_empty(){lines.push(format!("{}: {}",tr("Daemon-reported conversation","Conversación informada por daemon"),v.conversation));}
        lines.push(format!("{}: {:?} · {}",tr("State","Estado"),v.stage,v.revision));
        if v.recovery_required{lines.push(tr("Recovery required","Requiere recuperación"));}
        if v.stop_pending{lines.push(tr("Stop requested; independent confirmation required","Parada solicitada; requiere confirmación independiente"));}
        if include_catalog{
        lines.push(tr("Registered accounts (metadata only)","Cuentas registradas (solo metadatos)"));
        if let Some(page)=self.current_catalog(){
            lines.push(format!("{} {}",tr("Page","Página"),self.cursors.len()+1));
            for (index,row) in page.accounts.iter().enumerate(){
                let state=if row.revoked{tr("Revoked","Revocada")}else if !row.subscription||row.epoch!=1{
                    tr("Unsupported registration","Registro no compatible")
                }else{tr("Login unverified","Login no verificado")};
                lines.push(format!("{} {} · epoch {} · {state}",if index==self.catalog_focus{"●"}else{"○"},row.account,row.epoch));
            }
            if page.accounts.is_empty(){lines.push(tr("No registered accounts","Sin cuentas registradas"));}
            if page.next.is_some(){lines.push(if self.cursors.len()+1>=MAX_CATALOG_PAGES{
                tr("Page limit reached; restart from first page","Límite de páginas alcanzado; vuelve a la primera")
            }else{tr("More registered accounts","Hay más cuentas registradas")});}
            if let Some(row)=page.accounts.get(self.catalog_focus){
                let count=self.targets.iter().filter(|t|t.account==row.account).count();
                if row.revoked||!row.subscription||row.epoch!=1{
                    lines.push(tr("Selected record cannot open a target","El registro seleccionado no permite abrir un destino"));
                }else if count==0{
                    lines.push(tr("No configured host for this account ID","Sin host configurado para este ID de cuenta"));
                }else if count>1{
                    lines.push(tr("Multiple configured sessions; use target selector","Varias sesiones configuradas; usa el selector de destinos"));
                }else{
                    lines.push(tr("Matching configured ID only; not a login grant","Solo coincide el ID configurado; no autoriza login"));
                }
            }
        }else{lines.push(tr("Catalog unavailable","Catálogo no disponible"));}
        }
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
    #[test]fn mapped_chat_reads_no_catalog_and_retires_selection(){
        let args=vec!["fixture","--claude-chat-runtimes","/runtime","s","a","/history","chat",
            "/other-runtime","t","b","/history","other"].into_iter().map(OsString::from).collect();
        let (_,targets)=split_args(args).expect("mapped targets");
        let mut v=View::default();assert!(v.configure_startup(targets).is_ok());
        assert!(v.matches_chat(Path::new("/history"),"chat"));
        assert!(!v.matches_chat(Path::new("/runtime"),"chat"));
        assert!(!v.matches_chat(Path::new("/history"),"other"));
        let r=v.begin_scoped(false).expect("chat request");
        assert!(!r.include_catalog&&r.after.is_none());
        assert!(!v.chat_lines(Locale::En).join(" ").contains("b · t"));
        assert!(v.chat_controls().iter().all(|c|matches!(c.id,"claude-stop"|"claude-withdraw-stop")));
        v.suspend();
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None,intent:false}));
        assert!(v.switch(v.selection_revision,true));
        assert!(v.matches_chat(Path::new("/history"),"other"));
        assert!(!v.matches_chat(Path::new("/history"),"chat"));
        assert!(v.begin().expect("provider request").include_catalog);
    }
    #[test]fn mapped_chat_rejects_legacy_and_cross_conversation_completions(){
        let args=vec!["fixture","--claude-chat-runtimes","/runtime","s","a","/history","chat"].into_iter().map(OsString::from).collect();
        let (_,targets)=split_args(args).unwrap();
        let mut v=View::default();assert!(v.configure_startup(targets).is_ok());
        let status=|chat:&str|Presentation{session:"s".into(),account:"a".into(),conversation:chat.into(),revision:1,stage:Stage::Idle,
            expires_ms:10,stopping:false,recovery_required:false,can_reselect:false,can_stop:true,stop_pending:false,observation:None};
        let deadline=Instant::now()+Duration::from_secs(10);
        for chat in ["","other"]{
            let r=v.begin_scoped(false).unwrap();
            assert!(v.complete(Completion{generation:r.generation,result:Ok((status(chat),deadline)),catalog:None,intent:false}));
            assert!(v.presentation().is_none());assert!(!v.stop_intent(v.generation,false));
        }
        let r=v.begin_scoped(false).unwrap();
        assert!(v.complete(Completion{generation:r.generation,result:Ok((status("chat"),deadline)),catalog:None,intent:false}));
        assert_eq!(v.presentation().unwrap().conversation,"chat");
        assert!(v.stop_intent(v.generation,false));
        let r=v.begin_scoped(false).unwrap();
        assert_eq!(r.stop.as_ref().unwrap().conversation,"chat");
        assert!(!r.include_catalog);
        assert!(v.complete(Completion{generation:r.generation,result:Ok((status("other"),deadline)),catalog:None,intent:true}));
        assert!(v.presentation().is_none());assert!(v.uncertain_stop);
    }
    #[test]fn pending_stop_review_survives_refresh_and_target_navigation(){
        let mut v=View::default();
        let status=|chat:&str,revision,stop_pending|Presentation{session:"s".into(),account:"a".into(),conversation:chat.into(),revision,stage:Stage::Idle,
            expires_ms:10,stopping:false,recovery_required:false,can_reselect:false,can_stop:false,stop_pending,observation:None};
        v.remember_pending(&status("chat",4,true));let before=v.close_state().unwrap();
        v.suspend();assert_eq!(v.close_state(),Some(before.clone()));
        v.remember_pending(&status("chat",3,false));assert_eq!(v.close_state(),Some(before));
        v.active=1;v.remember_pending(&status("other",1,false));assert!(v.close_state().is_some());
        v.active=0;v.remember_pending(&status("chat",5,false));assert!(v.close_state().is_none());
        v.remember_pending(&status("chat",6,true));v.remember_pending(&status("other",1,false));
        assert!(v.close_state().unwrap().uncertain);
        v.inflight_stop=true;assert!(v.close_state().unwrap().exchanging());v.suspend();
        assert!(!v.close_state().unwrap().exchanging());assert!(v.close_state().unwrap().uncertain);
    }
    #[test]fn inventory_navigation_requires_matching_host_and_supported_epoch(){
        let mut v=View::default();assert!(v.configure(vec![(PathBuf::from("/one"),"s".into(),"a".into()),(PathBuf::from("/two"),"t".into(),"b".into())]).is_ok());
        let mut row=ai_ipc::product_credentials::Account{id:"b".into(),epoch:2,provider:"claude".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None};
        assert!(v.inventory_target(Path::new("/two"),&row).is_none());row.epoch=1;
        assert!(v.inventory_target(Path::new("/one"),&row).is_none());
        row.revoked_ms=Some(2);assert!(v.inventory_target(Path::new("/two"),&row).is_none());row.revoked_ms=None;
        assert!(v.open_inventory_account(Path::new("/two"),&row));assert_eq!(v.active,1);
        assert!(!v.open_inventory_account(Path::new("/two"),&row));
    }
    #[test]fn catalog_page_and_row_actions_bind_current_generation(){
        let mut v=View::default();
        assert!(v.configure(vec![(PathBuf::from("/one"),"s".into(),"a".into()),
            (PathBuf::from("/two"),"s".into(),"b".into())]).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        let generation=r.generation;
        let deadline=Instant::now()+Duration::from_secs(10);
        let status=Presentation{session:"s".into(),account:"a".into(),conversation:String::new(),revision:1,stage:Stage::Idle,
            expires_ms:10,stopping:false,recovery_required:false,can_reselect:false,
            can_stop:true,stop_pending:false,observation:None};
        let page=wire::CatalogReply{session:"s".into(),account:"a".into(),
            accounts:vec![wire::CatalogAccount{account:"b".into(),epoch:1,subscription:true,revoked:false}],
            next:Some("b".into()),..Default::default()};
        assert!(v.complete(Completion{generation,result:Ok((status.clone(),deadline)),catalog:Some((page.clone(),deadline)),intent:false}));
        assert!(!v.catalog_page(generation+1,true));
        assert!(v.catalog_page(generation,true));
        let Some(next)=v.begin()else{panic!("next");};
        assert_eq!(next.after.as_deref(),Some("b"));
        assert!(!v.open_account(generation,0));
        assert!(v.complete(Completion{generation:next.generation,result:Ok((status.clone(),deadline)),catalog:None,intent:false}));
        assert!(v.catalog_page(next.generation,false));
        let Some(first)=v.begin()else{panic!("first");};
        assert!(first.after.is_none());
        assert!(v.complete(Completion{generation:first.generation,result:Ok((status,deadline)),catalog:Some((page,deadline)),intent:false}));
        assert!(v.open_account(first.generation,0));
        assert!(v.presentation().is_none());assert!(v.cursors.is_empty());
        assert_eq!(v.active,1);
    }
    #[test]fn explicit_targets_switch_and_retire_old_controls(){
        let mut v=View::default();
        assert!(v.configure(vec![(PathBuf::from("/one"),"s".into(),"a".into()),
            (PathBuf::from("/two"),"s".into(),"b".into())]).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        let revision=v.selection_revision;
        assert!(v.switch(revision,true));
        assert!(!v.switch(revision,false));
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None,intent:false}));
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
        assert!(v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None,intent:false}));
        assert_eq!(v.arm().map(Wake::delay),Some(FAILURE_BACKOFF));
    }
    #[test]fn selection_change_retires_pending_completion(){
        let mut v=View::default();
        assert!(v.select(Path::new("/fixture"),"s".into(),"a".into()).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        assert!(v.begin().is_none());
        assert!(v.select(Path::new("/fixture"),"s".into(),"b".into()).is_ok());
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None,intent:false}));
        assert!(v.presentation().is_none());
        assert!(v.lines(Locale::En).join(" ").contains("Claude · b"));
        v.disconnect();assert!(v.lines(Locale::En).is_empty());
    }
}
