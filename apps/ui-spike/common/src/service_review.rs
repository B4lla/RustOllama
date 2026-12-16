//! Explicit local metadata review backed by existing F17/F12 contracts.
//! No authentication, transport, executable installation, agent dispatch,
//! provider binding retention, real account connection, or credential reads.
use crate::{Action, ControlSpec, Locale, Panel, Text, catalog_capture::{self, Failure}};
use ai_domain::{ConversationId, OwnerId, ProjectId, Support, Version, WorkspaceId};
use ai_provider_gateway as gateway;
use ai_tool_broker::{Scope as BrokerScope, connectors::{self, ConnectorManager, Manifest, Transport}};
use serde::Deserialize;
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap, ffi::OsString, io, path::PathBuf,
    sync::{Arc,atomic::{AtomicBool,Ordering},mpsc::{self,Receiver,TryRecvError}},
    time::{SystemTime,UNIX_EPOCH}};

const MAX_MANIFEST:usize=2048;
const MAX_PROVIDER:usize=8192;
#[derive(Clone)]
pub(crate) struct Config{marketplace:Option<PathBuf>,provider:Option<PathBuf>}
#[derive(Clone)]
pub(crate) struct PlanningConfig{context:Option<PathBuf>,agents:Option<PathBuf>}
impl Config {
    fn path(&self,p:Panel)->Option<&PathBuf>{
        match p{Panel::Studio=>self.marketplace.as_ref(),Panel::Providers=>self.provider.as_ref(),_=>None}
    }
}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--service-review").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--service-review requires absolute manifest and provider-review files (or - for one)");
    if positions.len()!=1||i==0||i.checked_add(3)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,market,provider]=tail.as_slice()else{return Err(invalid());};
    let path=|p:&OsString|->io::Result<Option<PathBuf>>{
        if p=="-"{return Ok(None);}
        let p=PathBuf::from(p);if !p.is_absolute(){return Err(invalid());}Ok(Some(p))
    };
    let marketplace=path(market)?;let provider=path(provider)?;
    if marketplace==provider{return Err(invalid());}
    Ok((args,Some(Config{marketplace,provider})))
}
pub(crate) fn split_planning_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<PlanningConfig>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--planning-review").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--planning-review requires absolute context and agent-plan files (or - for one)");
    if positions.len()!=1||i==0||i.checked_add(3)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,context,agents]=tail.as_slice()else{return Err(invalid());};
    let path=|p:&OsString|->io::Result<Option<PathBuf>>{
        if p=="-"{return Ok(None);}
        let p=PathBuf::from(p);if !p.is_absolute(){return Err(invalid());}Ok(Some(p))
    };
    let context=path(context)?;let agents=path(agents)?;
    if context==agents{return Err(invalid());}
    Ok((args,Some(PlanningConfig{context,agents})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestWire{connector:String,version:String,transport:TransportWire}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum TransportWire{RemoteHttp,LocalStdio}
fn valid_version(v:&str)->bool{
    !v.is_empty()&&v.len()<=128&&v!="."&&v!=".."&&v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))
}
fn manifest(raw:&[u8])->Result<Manifest,Failure>{
    if raw.len()>MAX_MANIFEST{return Err(Failure::Limit);}
    let w:ManifestWire=serde_json::from_slice(raw).map_err(|_|Failure::Invalid)?;
    if !connectors::INITIAL_CATALOG.contains(&w.connector.as_str())||!valid_version(&w.version){return Err(Failure::Invalid);}
    Ok(Manifest{connector:w.connector,version:w.version,manifest_sha256:Sha256::digest(raw).into(),
        transport:match w.transport{TransportWire::RemoteHttp=>Transport::RemoteHttp,TransportWire::LocalStdio=>Transport::LocalStdio}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeWire{owner:String,workspace:String,project:Option<String>,conversation:String}
impl ScopeWire{
    fn typed(self)->Result<gateway::Scope,Failure>{
        Ok(gateway::Scope{owner:OwnerId::parse(&self.owner).map_err(|_|Failure::Invalid)?,
            workspace:WorkspaceId::parse(&self.workspace).map_err(|_|Failure::Invalid)?,
            project:self.project.as_deref().map(ProjectId::parse).transpose().map_err(|_|Failure::Invalid)?,
            conversation:ConversationId::parse(&self.conversation).map_err(|_|Failure::Invalid)?})
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountKeyWire{owner:String,provider:ProviderWire,account:String}
#[derive(Clone,Copy,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum ProviderWire{Local,Codex,Claude}
impl ProviderWire{
    fn id(self)->&'static str{match self{Self::Local=>"local",Self::Codex=>"codex",Self::Claude=>"claude"}}
    fn billing(self)->gateway::Billing{match self{Self::Local=>gateway::Billing::Local,_=>gateway::Billing::Subscription}}
}
impl AccountKeyWire{
    fn typed(self)->Result<gateway::AccountKey,Failure>{
        Ok(gateway::AccountKey{owner:OwnerId::parse(&self.owner).map_err(|_|Failure::Invalid)?,
            provider:gateway::ProviderId::parse(self.provider.id()).map_err(|_|Failure::Invalid)?,
            account:gateway::AccountId::parse(&self.account).map_err(|_|Failure::Invalid)?})
    }
}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum BillingWire{Api,Subscription,Local,Unknown}
impl BillingWire{
    fn typed(self)->gateway::Billing{match self{Self::Api=>gateway::Billing::Api,Self::Subscription=>gateway::Billing::Subscription,
        Self::Local=>gateway::Billing::Local,Self::Unknown=>gateway::Billing::Unknown}}
}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum StateWire{Unknown,Active,Expired,Revoked}
impl StateWire{
    fn typed(self)->gateway::AccountState{match self{Self::Unknown=>gateway::AccountState::Unknown,Self::Active=>gateway::AccountState::Active,
        Self::Expired=>gateway::AccountState::Expired,Self::Revoked=>gateway::AccountState::Revoked}}
}
#[derive(Deserialize)]
#[serde(rename_all="snake_case")]
enum ModeWire{Inference,NativeAgent}
impl ModeWire{
    fn typed(self)->gateway::Mode{match self{Self::Inference=>gateway::Mode::Inference,Self::NativeAgent=>gateway::Mode::NativeAgent}}
}
#[derive(Clone,Copy,Default,Deserialize)]
#[serde(rename_all="snake_case")]
enum SupportWire{#[default] Unknown,Unsupported,Supported}
impl SupportWire{
    fn typed(self)->Support{match self{Self::Unknown=>Support::Unknown,Self::Unsupported=>Support::Unsupported,Self::Supported=>Support::Supported}}
}
#[derive(Default,Deserialize)]
#[serde(default,deny_unknown_fields)]
struct CapabilityWire{
    chat:SupportWire,agent:SupportWire,image:SupportWire,reasoning_levels:SupportWire,
    tool_toggles:SupportWire,native_subagents:SupportWire,context:SupportWire,compaction:SupportWire,
    resume:SupportWire,fork:SupportWire,token_usage:SupportWire,rate_windows:SupportWire,
    reset_time:SupportWire,cost:SupportWire,permissions:SupportWire,cancellation:SupportWire,
}
impl CapabilityWire{
    fn typed(self)->gateway::Capabilities{gateway::Capabilities{
        chat:self.chat.typed(),agent:self.agent.typed(),image:self.image.typed(),reasoning_levels:self.reasoning_levels.typed(),
        tool_toggles:self.tool_toggles.typed(),native_subagents:self.native_subagents.typed(),context:self.context.typed(),
        compaction:self.compaction.typed(),resume:self.resume.typed(),fork:self.fork.typed(),token_usage:self.token_usage.typed(),
        rate_windows:self.rate_windows.typed(),reset_time:self.reset_time.typed(),cost:self.cost.typed(),
        permissions:self.permissions.typed(),cancellation:self.cancellation.typed(),
    }}
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectionWire{scope:ScopeWire,account:AccountKeyWire,model:String,mode:ModeWire,effort:Option<String>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileWire{scope:ScopeWire,key:AccountKeyWire,state:StateWire,billing:BillingWire,valid_until_ms:u64}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NegotiatedWire{account:AccountKeyWire,model:String,revision:String,major:u16,minor:u16,
    valid_until_ms:u64,capabilities:CapabilityWire,efforts:Vec<String>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderReviewWire{selection:SelectionWire,profile:ProfileWire,negotiated:NegotiatedWire}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Gate{ContractRejected(gateway::Error),PolicyBlocked,ContractPass(gateway::Harness)}
struct ProviderReview{provider:ProviderWire,gate:Gate,observed_ms:u64,until_ms:u64,supported:usize,unknown:usize,unsupported:usize}
fn provider_review(raw:&[u8],now:u64)->Result<ProviderReview,Failure>{
    if raw.len()>MAX_PROVIDER{return Err(Failure::Limit);}
    let w:ProviderReviewWire=serde_json::from_slice(raw).map_err(|_|Failure::Invalid)?;
    let provider=w.selection.account.provider;
    let selection=gateway::Selection{scope:w.selection.scope.typed()?,account:w.selection.account.typed()?,
        model:gateway::ModelId::parse(&w.selection.model).map_err(|_|Failure::Invalid)?,mode:w.selection.mode.typed(),
        effort:w.selection.effort.as_deref().map(gateway::EffortId::parse).transpose().map_err(|_|Failure::Invalid)?};
    let profile=gateway::AccountSnapshot{scope:w.profile.scope.typed()?,key:w.profile.key.typed()?,
        state:w.profile.state.typed(),billing:w.profile.billing.typed(),valid_until_ms:w.profile.valid_until_ms};
    if w.negotiated.efforts.len()>32{return Err(Failure::Limit);}
    let negotiated=gateway::Negotiated{account:w.negotiated.account.typed()?,
        model:gateway::ModelId::parse(&w.negotiated.model).map_err(|_|Failure::Invalid)?,
        revision:gateway::NegotiationId::parse(&w.negotiated.revision).map_err(|_|Failure::Invalid)?,
        contract:Version::new(w.negotiated.major,w.negotiated.minor).map_err(|_|Failure::Invalid)?,
        valid_until_ms:w.negotiated.valid_until_ms,capabilities:w.negotiated.capabilities.typed(),
        efforts:w.negotiated.efforts.iter().map(|e|gateway::EffortId::parse(e).map_err(|_|Failure::Invalid)).collect::<Result<Vec<_>,_>>()?};
    let c=&negotiated.capabilities;
    let capabilities=[c.chat,c.agent,c.image,c.reasoning_levels,c.tool_toggles,c.native_subagents,c.context,c.compaction,
        c.resume,c.fork,c.token_usage,c.rate_windows,c.reset_time,c.cost,c.permissions,c.cancellation];
    let supported=capabilities.iter().filter(|&&s|s==Support::Supported).count();
    let unsupported=capabilities.iter().filter(|&&s|s==Support::Unsupported).count();
    let unknown=capabilities.len()-supported-unsupported;
    let until_ms=profile.valid_until_ms.min(negotiated.valid_until_ms);
    // This is a structural review of untrusted declarations. The binding is
    // dropped immediately. Neither a pass nor these timestamps are authority.
    let gate=match gateway::Binding::admit(selection,&profile,&negotiated,now){
        Err(e)=>Gate::ContractRejected(e),
        Ok(_) if profile.billing!=provider.billing()=>Gate::PolicyBlocked,
        Ok(binding)=>Gate::ContractPass(binding.harness()),
    };
    Ok(ProviderReview{provider,gate,observed_ms:now,until_ms,supported,unknown,unsupported})
}
fn now_ms()->Result<u64,Failure>{
    let t=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Failure::Invalid)?;
    u64::try_from(t.as_millis()).map_err(|_|Failure::Invalid)
}
fn manager()->Result<ConnectorManager,Failure>{
    let mut epoch=[0;32];getrandom::fill(&mut epoch).map_err(|_|Failure::Io)?;
    // Isolated UI metadata namespace, never an authenticated product scope.
    let scope=BrokerScope{owner:OwnerId::parse("ui-metadata-lab").map_err(|_|Failure::Invalid)?,
        workspace:WorkspaceId::parse("ui-metadata-lab").map_err(|_|Failure::Invalid)?,
        project:None,conversation:Some(ConversationId::parse("ui-metadata-lab").map_err(|_|Failure::Invalid)?)};
    ConnectorManager::new(scope,epoch).map_err(|_|Failure::Invalid)
}
enum Review{Manifest(Manifest),Provider(ProviderReview),Context(crate::planning_review::ContextReview),Agents(crate::planning_review::AgentReview),Browser(crate::browser_review::Snapshot),
    #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
    Database(ai_persistence::OfflineSnapshot),
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    Auth(ai_ipc::provider_auth::Reply),
    #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
    Credentials(ai_ipc::product_credentials::Reply),
    #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
    CredentialAccount{reply:ai_ipc::product_credentials::Reply,id:String,epoch:u64},
}
struct Pending{panel:Panel,cancel:Arc<AtomicBool>,rx:Receiver<Result<Review,Failure>>}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Command{Read,Poll,Cancel,Apply,Select(u8),Rollback,Remove,ProviderPrevious,ProviderNext,AuthPropose(u8),AuthWithdraw(u8),CredentialsNextPage,CredentialsInspect,NativeAuth(u8)}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Notice{Failed,MetadataChanged}
#[derive(Default)]
pub(crate) struct View{
    config:Option<Config>,planning:Option<PlanningConfig>,browser:Option<crate::browser_review::Config>,
    #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
    db:Option<crate::db_review::Config>,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    auth:Option<PathBuf>,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    credentials:Option<PathBuf>,
    #[cfg(all(windows,feature="windows-product-ipc"))]
    windows_catalogue:Option<crate::windows_provider_catalogue::Config>,
    #[cfg(all(windows,feature="windows-product-ipc"))]
    native_auth:Option<crate::windows_native_auth::View>,
    revision:u64,pending:Option<Pending>,result:Option<(Panel,Result<Review,Failure>)>,
    manager:Option<ConnectorManager>,previous:BTreeMap<String,Manifest>,selected:Option<u8>,provider_selected:Option<usize>,
}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn seed(slot:u8)->Option<&'static str>{connectors::INITIAL_CATALOG.get(usize::from(slot)).copied()}
impl View{
    pub(crate) fn configure(&mut self,c:Config){self.config=Some(c);}
    pub(crate) fn configure_planning(&mut self,c:PlanningConfig){self.planning=Some(c);}
    pub(crate) fn configure_browser(&mut self,c:crate::browser_review::Config){self.browser=Some(c);}
    #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
    pub(crate) fn configure_db(&mut self,c:crate::db_review::Config){self.db=Some(c);}
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn configure_auth(&mut self,dir:PathBuf){self.auth=Some(dir);}
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn configure_credentials(&mut self,dir:PathBuf){self.credentials=Some(dir);}
    #[cfg(all(windows,feature="windows-product-ipc"))]
    pub(crate) fn configure_windows_catalogue(&mut self,config:crate::windows_provider_catalogue::Config){self.windows_catalogue=Some(config);}
    #[cfg(all(windows,feature="windows-product-ipc"))]
    pub(crate) fn configure_windows_auth(&mut self,config:crate::windows_provider_catalogue::Config,exe:PathBuf){self.native_auth=Some(crate::windows_native_auth::View::new(config,exe));}
    fn native_blocks_catalogue(&self,p:Panel)->bool{
        #[cfg(all(windows,feature="windows-product-ipc"))]
        {p==Panel::Providers&&self.native_auth.as_ref().is_some_and(|v|v.blocks_catalogue())}
        #[cfg(not(all(windows,feature="windows-product-ipc")))]
        {let _=p;false}
    }
    fn native_enabled(&self,p:Panel,step:u8)->bool{
        #[cfg(all(windows,feature="windows-product-ipc"))]
        {p==Panel::Providers&&self.pending.is_none()&&self.native_auth.as_ref().is_some_and(|v|v.enabled(step))}
        #[cfg(not(all(windows,feature="windows-product-ipc")))]
        {let _=(p,step);false}
    }
    fn credentials_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {p==Panel::Providers&&self.credentials.is_some()}
        #[cfg(all(windows,feature="windows-product-ipc"))]
        {p==Panel::Providers&&self.windows_catalogue.is_some()}
        #[cfg(not(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc"))))]
        {let _=p;false}
    }
    pub(crate) fn live_provider_panel(&self,p:Panel)->bool{self.auth_panel(p)||self.credentials_panel(p)}
    fn credentials_next(&self,p:Panel)->bool{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        {self.credentials_panel(p)&&self.pending.is_none()&&matches!(&self.result,Some((Panel::Providers,Ok(Review::Credentials(r)))) if crate::product_credentials_view::next(r).is_some())}
        #[cfg(not(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc"))))]
        {let _=p;false}
    }
    #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
    fn exact_request(&self,p:Panel)->Option<ai_ipc::product_credentials::Request>{
        if !self.credentials_panel(p)||self.pending.is_some(){return None;}
        let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return None;};
        crate::product_credentials_view::exact(page,self.provider_selected?)
    }
    fn credentials_inspect(&self,p:Panel)->bool{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        {self.exact_request(p).is_some()}
        #[cfg(not(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc"))))]
        {let _=p;false}
    }
    pub(crate) fn auth_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {p==Panel::Providers&&self.auth.is_some()&&!self.credentials_panel(p)}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=p;false}
    }
    fn auth_command(&self,p:Panel,step:u8,withdraw:bool)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {self.auth_panel(p)&&self.pending.is_none()&&matches!(&self.result,Some((Panel::Providers,Ok(Review::Auth(r)))) if crate::provider_auth_view::command(r,step,withdraw).is_some())}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=(p,step,withdraw);false}
    }
    fn database_panel(&self,p:Panel)->bool{
        if self.auth_panel(p)||self.credentials_panel(p){return false;}
        #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
        { self.db.is_some() && crate::db_review::supports(p) }
        #[cfg(not(all(any(target_os="linux",windows),feature="offline-db")))]
        { let _=p;false }
    }
    fn path(&self,p:Panel)->Option<&PathBuf>{match p{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        Panel::Providers if self.credentials.is_some()=>self.credentials.as_ref(),
        #[cfg(all(windows,feature="windows-product-ipc"))]
        Panel::Providers if self.windows_catalogue.is_some()=>Some(&self.windows_catalogue.as_ref()?.root),
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        Panel::Providers if self.auth.is_some()=>self.auth.as_ref(),
        #[cfg(all(target_os="linux",feature="offline-db"))]
        Panel::Chat|Panel::Library|Panel::Settings=>Some(self.db.as_ref()?.path()),
        #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
        Panel::Providers if self.db.is_some()=>Some(self.db.as_ref()?.path()),
        Panel::Browser=>Some(self.browser.as_ref()?.path()),
        Panel::Context=>self.planning.as_ref()?.context.as_ref(),Panel::Agents=>self.planning.as_ref()?.agents.as_ref(),
        _=>self.config.as_ref()?.path(p)}}
    pub(crate) fn visible(&self,p:Panel)->bool{self.path(p).is_some()}
    fn installed(&self,id:&str)->Option<&Manifest>{self.manager.as_ref()?.installed().find(|m|m.connector==id)}
    fn selected_id(&self)->Option<&'static str>{seed(self.selected?)}
    fn advance(&mut self)->bool{if let Some(n)=self.revision.checked_add(1){self.revision=n;true}else{false}}
    pub(crate) fn navigate(&mut self,from:Panel,to:Panel){
        if from==to||!self.visible(from){return;}
        #[cfg(all(windows,feature="windows-product-ipc"))]
        if from==Panel::Providers{if let Some(v)=&mut self.native_auth{v.leave();}}
        if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}
        self.result=None;self.provider_selected=None;let _=self.advance();
    }
    fn provider_count(&self)->usize{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        if let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result{return page.accounts.len();}
        #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
        if let Some((Panel::Providers,Ok(Review::Database(snapshot))))=&self.result{
            return crate::db_review::provider_count(snapshot);
        }
        0
    }
    fn enabled(&self,p:Panel,c:Command)->bool{
        if !self.visible(p)||self.revision==u64::MAX{return false;}
        match c{
            Command::Read=>self.pending.is_none()&&!self.native_blocks_catalogue(p),
            Command::Poll=>self.pending.is_some(),
            Command::Cancel=>self.pending.as_ref().is_some_and(|p|!p.cancel.load(Ordering::Acquire))||self.result.is_some(),
            Command::Apply=>p==Panel::Studio&&self.pending.is_none()&&matches!(&self.result,Some((Panel::Studio,Ok(Review::Manifest(m))) if self.installed(&m.connector)!=Some(m)),
            Command::CredentialsNextPage=>!self.native_blocks_catalogue(p)&&self.credentials_next(p),
            Command::CredentialsInspect=>!self.native_blocks_catalogue(p)&&self.credentials_inspect(p),
            Command::NativeAuth(step)=>self.native_enabled(p,step),
            Command::AuthPropose(step)=>self.auth_command(p,step,false),
            Command::AuthWithdraw(step)=>self.auth_command(p,step,true),
            Command::ProviderPrevious=>p==Panel::Providers&&self.pending.is_none()&&self.provider_selected.is_some_and(|i|i>0&&i<self.provider_count()),
            Command::ProviderNext=>p==Panel::Providers&&self.pending.is_none()&&self.provider_count()>0&&self.provider_selected.is_none_or(|i|i.checked_add(1).is_some_and(|n|n<self.provider_count())),
            Command::Select(slot)=>p==Panel::Studio&&seed(slot).is_some()&&self.selected!=Some(slot),
            Command::Rollback=>p==Panel::Studio&&self.pending.is_none()&&self.selected_id().is_some_and(|id|self.previous.contains_key(id)&&self.installed(id).is_some()),
            Command::Remove=>p==Panel::Studio&&self.pending.is_none()&&self.selected_id().is_some_and(|id|self.installed(id).is_some()),
        }
    }
    fn action(&self,p:Panel,c:Command)->Option<Action>{
        self.enabled(p,c).then_some(Action::ServiceReview{panel:p,revision:self.revision,command:c})
    }
    pub(crate) fn controls(&self,p:Panel)->Vec<ControlSpec>{
        if !self.visible(p){return Vec::new();}
        let mut controls=vec![
            ("service-review-read",if self.auth_panel(p)||self.credentials_panel(p){Text::AuthStatus}else if self.database_panel(p){Text::OfflineDbRead}else{Text::ServiceReviewRead},Command::Read,false),
            ("service-review-poll",Text::ServiceReviewPoll,Command::Poll,false),
            ("service-review-cancel",Text::ServiceReviewCancel,Command::Cancel,false),
        ];
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.auth_panel(p){
            for (id,label,step) in crate::provider_auth_view::STEPS{
                if self.auth_command(p,step,false){controls.push((id,label,Command::AuthPropose(step),false));}
                if self.auth_command(p,step,true){controls.push(("auth-withdraw",Text::AuthWithdraw,Command::AuthWithdraw(step),false));}
            }
        }
        if self.credentials_panel(p){
            controls.push(("credential-next-page",Text::Next,Command::CredentialsNextPage,false));
            controls.push(("credential-exact-account",Text::CredentialsInspect,Command::CredentialsInspect,false));
        }
        #[cfg(all(windows,feature="windows-product-ipc"))]
        if p==Panel::Providers&&self.native_auth.is_some(){
            controls.extend(crate::windows_native_auth::CONTROLS.into_iter().map(|(id,label,step)|(id,label,Command::NativeAuth(step),false)));
        }
        if p==Panel::Providers&&self.provider_count()>0{
            controls.extend([
                ("provider-account-previous",Text::Previous,Command::ProviderPrevious,false),
                ("provider-account-next",Text::Next,Command::ProviderNext,false),
            ]);
        }
        if p==Panel::Studio{
            controls.extend([
                ("service-select-vercel",Text::SettingsVercel,Command::Select(0),self.selected==Some(0)),
                ("service-select-stripe",Text::SettingsStripe,Command::Select(1),self.selected==Some(1)),
                ("service-select-neon",Text::SettingsNeon,Command::Select(2),self.selected==Some(2)),
                ("service-select-clerk",Text::SettingsClerk,Command::Select(3),self.selected==Some(3)),
                ("service-select-supabase",Text::SettingsSupabase,Command::Select(4),self.selected==Some(4)),
                ("service-review-apply",Text::ServiceMetadataApply,Command::Apply,false),
                ("service-review-rollback",Text::ServiceMetadataRollback,Command::Rollback,false),
                ("service-review-remove",Text::ServiceMetadataRemove,Command::Remove,false),
            ]);
        }
        controls.into_iter().map(|(id,label,c,selected)|ControlSpec{id,label,action:self.action(p,c),selected}).collect()
    }
    fn read(&mut self,p:Panel)->Option<Notice>{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        if self.credentials_panel(p){return self.credentials_send(crate::product_credentials_view::first());}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.auth_panel(p){return self.auth_send(crate::provider_auth_view::status());}
        let path=self.path(p)?.clone();self.result=None;self.provider_selected=None;
        let browser_review=if p==Panel::Browser{self.browser.clone()}else{None};
        #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
        let db_request=self.db.as_ref().and_then(|c|c.request(p));
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-service-review".into()).spawn(move||{
            let result=(||{
                if let Some(config)=browser_review{return config.run(&flag).map(Review::Browser);}
                #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
                if let Some(request)=db_request{return crate::db_review::run(&path,request,&flag).map(Review::Database);}
                let limit=match p{Panel::Studio=>MAX_MANIFEST,Panel::Providers=>MAX_PROVIDER,
                    Panel::Context|Panel::Agents=>crate::planning_review::MAX_BYTES,_=>return Err(Failure::Invalid)};
                let bytes=catalog_capture::read_bytes(&path,limit,&flag)?;
                let result=match p{
                    Panel::Studio=>Review::Manifest(manifest(&bytes)?),
                    Panel::Providers=>Review::Provider(provider_review(&bytes,now_ms()?)?),
                    Panel::Context=>Review::Context(crate::planning_review::context_review(&bytes,&flag)?),
                    Panel::Agents=>Review::Agents(crate::planning_review::agent_review(&bytes,&flag)?),
                    _=>return Err(Failure::Invalid),
                };
                catalog_capture::check(&flag)?;Ok(result)
            })();
            let _=tx.send(result);
        });
        if worker.is_err(){self.result=Some((p,Err(Failure::Io)));return Some(Notice::Failed);}
        self.pending=Some(Pending{panel:p,cancel,rx});None
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn auth_send(&mut self,request:ai_ipc::provider_auth::Request)->Option<Notice>{
        let dir=self.auth.clone()?;self.result=None;self.provider_selected=None;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-auth-intent".into()).spawn(move||{
            let _=tx.send(crate::provider_auth_view::run(&dir,request,&flag).map(Review::Auth));
        });
        if worker.is_err(){self.result=Some((Panel::Providers,Err(Failure::Io)));return Some(Notice::Failed);}
        self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});None
    }
    #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
    fn credentials_send(&mut self,request:ai_ipc::product_credentials::Request)->Option<Notice>{
        #[cfg(target_os="linux")]
        let dir=self.credentials.clone()?;
        #[cfg(windows)]
        let config=self.windows_catalogue.clone()?;
        self.result=None;self.provider_selected=None;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-credential-inventory".into()).spawn(move||{
            let exact=(request.operation==ai_ipc::product_credentials::Operation::Account as i32)
                .then(||(request.after_id.clone(),request.after_epoch));
            #[cfg(target_os="linux")]
            let response=crate::product_credentials_view::run(&dir,request,&flag);
            #[cfg(windows)]
            let response=config.run(request,&flag);
            let result=response.map(|reply|match exact{
                Some((id,epoch))=>Review::CredentialAccount{reply,id,epoch},
                None=>Review::Credentials(reply),
            });
            let _=tx.send(result);
        });
        if worker.is_err(){self.result=Some((Panel::Providers,Err(Failure::Io)));return Some(Notice::Failed);}
        self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});None
    }
    fn credentials_page(&mut self)->Option<Notice>{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        {
            let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return Some(Notice::Failed);};
            let Some(request)=crate::product_credentials_view::next(page)else{return Some(Notice::Failed);};
            self.credentials_send(request)
        }
        #[cfg(not(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc"))))]
        {Some(Notice::Failed)}
    }
    fn credentials_exact(&mut self,p:Panel)->Option<Notice>{
        #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
        {
            let Some(request)=self.exact_request(p)else{return Some(Notice::Failed);};
            self.credentials_send(request)
        }
        #[cfg(not(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc"))))]
        {let _=p;Some(Notice::Failed)}
    }
    fn auth_action(&mut self,step:u8,withdraw:bool)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            let Some((Panel::Providers,Ok(Review::Auth(r))))=&self.result else{return Some(Notice::Failed);};
            let Some(request)=crate::provider_auth_view::command(r,step,withdraw)else{return Some(Notice::Failed);};
            self.auth_send(request)
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=(step,withdraw);Some(Notice::Failed)}
    }
    fn poll(&mut self,p:Panel)->Option<Notice>{
        let pending=self.pending.as_ref()?;
        let result=match pending.rx.try_recv(){Err(TryRecvError::Empty)=>return None,Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        let origin=pending.panel;
        let discard=pending.cancel.load(Ordering::Acquire)||p!=origin;
        self.pending=None;if discard{return None;}
        let failed=result.is_err();self.result=Some((origin,result));
        failed.then_some(Notice::Failed)
    }
    fn apply_manifest(&mut self)->Result<(),Failure>{
        let Some((Panel::Studio,Ok(Review::Manifest(m))))=self.result.take()else{return Err(Failure::Invalid);};
        let previous=self.installed(&m.connector).cloned();
        let slot=connectors::INITIAL_CATALOG.iter().position(|&id|id==m.connector).ok_or(Failure::Invalid)?;
        let id=m.connector.clone();
        if self.manager.is_none(){self.manager=Some(manager()?);}
        self.manager.as_mut().ok_or(Failure::Invalid)?.install_reviewed(m).map_err(|_|Failure::Invalid)?;
        if let Some(old)=previous{self.previous.insert(id,old);}else{self.previous.remove(&id);}
        self.selected=Some(slot as u8);Ok(())
    }
    fn rollback(&mut self)->Result<(),Failure>{
        let id=self.selected_id().ok_or(Failure::Invalid)?;
        let m=self.previous.get(id).cloned().ok_or(Failure::Invalid)?;
        self.manager.as_mut().ok_or(Failure::Invalid)?.install_reviewed(m).map_err(|_|Failure::Invalid)?;
        self.previous.remove(id);self.result=None;Ok(())
    }
    fn remove(&mut self)->Result<(),Failure>{
        let id=self.selected_id().ok_or(Failure::Invalid)?;
        self.manager.as_mut().ok_or(Failure::Invalid)?.uninstall(id).map_err(|_|Failure::Invalid)?;
        self.previous.remove(id);self.result=None;Ok(())
    }
    pub(crate) fn apply(&mut self,p:Panel,revision:u64,c:Command)->(bool,Option<Notice>){
        if self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c})||!self.advance(){return (false,None);}
        let notice=match c{
            Command::Read=>self.read(p),Command::Poll=>self.poll(p),
            Command::CredentialsNextPage=>self.credentials_page(),
            Command::CredentialsInspect=>self.credentials_exact(p),
            Command::NativeAuth(step)=>{
                #[cfg(all(windows,feature="windows-product-ipc"))]
                {if self.native_auth.as_mut().is_some_and(|v|v.apply(step).is_ok()){None}else{Some(Notice::Failed)}}
                #[cfg(not(all(windows,feature="windows-product-ipc")))]
                {let _=step;Some(Notice::Failed)}
            },
            Command::AuthPropose(step)=>self.auth_action(step,false),Command::AuthWithdraw(step)=>self.auth_action(step,true),
            Command::Cancel=>{if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}self.result=None;self.provider_selected=None;None},
            Command::ProviderPrevious=>{self.provider_selected=self.provider_selected.and_then(|i|i.checked_sub(1));None},
            Command::ProviderNext=>{self.provider_selected=Some(self.provider_selected.map_or(0,|i|i+1));None},
            Command::Select(slot)=>{self.selected=Some(slot);None},
            Command::Apply|Command::Rollback|Command::Remove=>{
                let result=match c{Command::Apply=>self.apply_manifest(),Command::Rollback=>self.rollback(),_=>self.remove()};
                match result{Ok(())=>Some(Notice::MetadataChanged),Err(e)=>{self.result=Some((p,Err(e)));Some(Notice::Failed)}}
            }
        };
        (true,notice)
    }
    pub(crate) fn lines(&self,p:Panel,l:Locale)->Vec<String>{
        if !self.visible(p){return Vec::new();}
        let mut rows=vec![if self.credentials_panel(p){
            #[cfg(all(windows,feature="windows-product-ipc"))]
            {tr(l,"Windows on-demand credential catalogue · read-only","Catálogo de credenciales Windows bajo demanda · solo lectura")}
            #[cfg(not(all(windows,feature="windows-product-ipc")))]
            {tr(l,"Live credential inventory · read-only","Inventario vivo de credenciales · solo lectura")}
        }else if self.auth_panel(p){
            tr(l,"Live local authentication requests · host confirmation required","Solicitudes locales de autenticación · requieren confirmación del host")
        }else if self.database_panel(p){
            tr(l,"Offline SQLite · direct local owner read","SQLite offline · lectura directa del propietario local")
        }else if p==Panel::Browser{
            tr(l,"Reviewed browser capture · inert source, no network or model grant","Captura web revisada · fuente inerte, sin red ni permiso para el modelo")
        }else if p==Panel::Studio{
            tr(l,"Connector metadata laboratory · no packages, accounts or tools installed","Laboratorio de metadatos de conectores · sin paquetes, cuentas ni herramientas instalados")
        }else if p==Panel::Context{tr(l,"Context ledger review · declared metadata only","Revisión del ledger de contexto · solo metadatos declarados")}
        else if p==Panel::Agents{tr(l,"Delegation plan review · no runtime queue","Revisión del plan de delegación · sin cola de ejecución")}
        else{tr(l,"Provider contract review · declared input, not authenticated","Revisión de contrato de proveedor · entrada declarada, sin autenticar")}.into()];
        if p==Panel::Studio{
            for id in connectors::INITIAL_CATALOG{
                let status=if let Some(m)=self.installed(id){
                    format!("{} {} · SHA-256 {}",tr(l,"metadata version","versión de metadatos"),m.version,hex(&m.manifest_sha256))
                }else{tr(l,"not registered in this window","sin registrar en esta ventana").into()};
                rows.push(format!("{id}: {status}"));
            }
            rows.push(format!("{}: {}",tr(l,"Rollback/remove target","Destino de revertir/eliminar"),self.selected_id().unwrap_or("—")));
            rows.push(tr(l,"Local metadata only; zero effective tools, no endpoints, execution, connection or persistence.",
                "Solo metadatos locales; cero herramientas efectivas, sin endpoints, ejecución, conexión ni persistencia.").into());
        }
        #[cfg(all(windows,feature="windows-product-ipc"))]
        if p==Panel::Providers{if let Some(v)=&self.native_auth{
            rows.extend(v.lines(l));
            // Join only display metadata from the captured canonical page.
            // A missing row on a page is not evidence of no registration.
            if let Some(id)=v.selected_profile(){
                if let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result{
                    let matches:Vec<_>=page.accounts.iter().filter(|a|a.id==id&&a.provider=="claude").collect();
                    if matches.is_empty(){
                        rows.push(tr(l,"Selected native profile: no matching canonical account on this page.","Perfil nativo seleccionado: sin cuenta canónica coincidente en esta página.").into());
                    }else{
                        for a in matches{
                            let state=if a.revoked_ms.is_some(){tr(l,"revoked","revocada")}else{tr(l,"recorded","registrada")};
                            rows.push(format!("{}: {} / {} · {state}",tr(l,"Matching canonical identifier (not login proof)","Identificador canónico coincidente (no prueba de login)"),a.id,a.epoch));
                        }
                    }
                }
            }
        }}
        if self.auth_panel(p){rows.push(tr(l,"Cancelling a local read does not withdraw a submitted intent. Refresh status to withdraw explicitly.","Cancelar una lectura local no retira una solicitud enviada. Actualiza el estado para retirarla explícitamente.").into());}
        if let Some(pending)=&self.pending{
            rows.push(if pending.cancel.load(Ordering::Acquire){tr(l,"Cancelled read draining; poll before retry.","Lectura cancelada en curso; consulta antes de repetir.")}
                else if self.credentials_panel(p){tr(l,"Reading local credential service; poll for result.","Consultando servicio local de credenciales; consulta el resultado.")}
                else if self.database_panel(p){tr(l,"Reading existing database; poll for result.","Consultando base de datos existente; consulta el resultado.")}
                else{tr(l,"Reading bounded file; poll for result.","Leyendo archivo acotado; consulta el resultado.")}.into());
        }
        if let Some((origin,result))=&self.result{if *origin==p{match result{
            Err(e)=>rows.push(catalog_capture::failure_text(l,*e).into()),
            Ok(Review::Manifest(m))=>{
                rows.push(format!("{}: {} / {} · SHA-256 {}",tr(l,"Reviewed candidate","Candidato revisado"),m.connector,m.version,hex(&m.manifest_sha256)));
                rows.push(format!("{}: {}",tr(l,"Declared transport (not opened)","Transporte declarado (no abierto)"),
                    match m.transport{Transport::RemoteHttp=>"remote_http",Transport::LocalStdio=>"local_stdio"}));
                rows.push(tr(l,"Confirm registers only this exact metadata snapshot. A newer version discards prior connection metadata.",
                    "Confirmar registra solo esta captura exacta de metadatos. Una versión nueva descarta metadatos de conexión previos.").into());
            }
            #[cfg(all(any(target_os="linux",windows),feature="offline-db"))]
            Ok(Review::Database(r))=>{
                rows.extend(crate::db_review::lines(r,l));
                if p==Panel::Providers{rows.extend(crate::db_review::selected_provider_lines(r,self.provider_selected,l));}
            },
            #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
            Ok(Review::Auth(r))=>rows.extend(crate::provider_auth_view::lines(r,l)),
            #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
            Ok(Review::Credentials(r))=>rows.extend(crate::product_credentials_view::lines(r,self.provider_selected,l)),
            #[cfg(any(all(target_os="linux",feature="diagnostic-ipc"),all(windows,feature="windows-product-ipc")))]
            Ok(Review::CredentialAccount{reply,id,epoch})=>rows.extend(crate::product_credentials_view::exact_lines(reply,id,*epoch,l)),
            Ok(Review::Browser(r))=>rows.extend(r.lines(l)),
            Ok(Review::Context(r))=>rows.extend(r.lines(l)),
            Ok(Review::Agents(r))=>rows.extend(r.lines(l)),
            Ok(Review::Provider(r))=>{
                rows.push(format!("{}: {} · {}: {}",tr(l,"Declared provider","Proveedor declarado"),r.provider.id(),
                    tr(l,"Observed at Unix ms","Observado en Unix ms"),r.observed_ms));
                rows.push(format!("{}: {} · {}: {} · {}: {}",tr(l,"Declared supported","Soportadas declaradas"),r.supported,
                    tr(l,"Unsupported","No soportadas"),r.unsupported,tr(l,"Unknown","Desconocidas"),r.unknown));
                rows.push(format!("{}: {}",tr(l,"Declared earliest expiry Unix ms","Primera caducidad declarada Unix ms"),r.until_ms));
                let status=match r.gate{
                    Gate::ContractRejected(e)=>format!("{}: {e:?}",tr(l,"Gateway contract rejected","Contrato gateway rechazado")),
                    Gate::PolicyBlocked=>tr(l,"Blocked by zero-additional-API-budget billing policy.","Bloqueado por política de presupuesto API adicional cero.").into(),
                    Gate::ContractPass(h)=>format!("{}: {}",tr(l,"Structural pass only; declared harness","Solo validación estructural; harness declarado"),
                        match h{gateway::Harness::Host=>"host",gateway::Harness::Provider=>"provider"}),
                };
                rows.push(status);
                rows.push(tr(l,"No authenticated account, quota or capability evidence. Binding discarded. No launch, selection or permission granted.",
                    "Sin evidencia autenticada de cuenta, cuota o capacidades. Binding descartado. Sin inicio, selección ni permiso.").into());
            }
        }}}
        rows
    }
}
impl Drop for View{fn drop(&mut self){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}}}

#[cfg(test)]
mod tests{
    use super::*;
    fn config()->io::Result<Config>{let p=std::env::current_dir()?;Ok(Config{marketplace:Some(p.join("manifest")),provider:Some(p.join("provider"))})}
    fn m(version:&str)->Result<Manifest,Failure>{manifest(format!(r#"{{"connector":"vercel","version":"{version}","transport":"remote_http"}}"#).as_bytes())}
    fn wire()->serde_json::Value{
        let scope=serde_json::json!({"owner":"o","workspace":"w","project":null,"conversation":"c"});
        let key=serde_json::json!({"owner":"o","provider":"codex","account":"a"});
        serde_json::json!({"selection":{"scope":scope.clone(),"account":key.clone(),"model":"m","mode":"native_agent","effort":null},
            "profile":{"scope":scope,"key":key.clone(),"state":"active","billing":"subscription","valid_until_ms":100},
            "negotiated":{"account":key,"model":"m","revision":"r","major":1,"minor":0,"valid_until_ms":90,"capabilities":{"agent":"supported"},"efforts":[]}})
    }
    fn review(v:&serde_json::Value,now:u64)->Result<ProviderReview,Failure>{provider_review(v.to_string().as_bytes(),now)}
    #[test]fn manifest_is_exact_bounded_no_endpoints_or_duplicate_fields(){
        assert!(m("1.2.3").is_ok());
        for raw in [r#"{"connector":"unknown","version":"1","transport":"remote_http"}"#,
            r#"{"connector":"vercel","version":"../x","transport":"remote_http"}"#,
            r#"{"connector":"vercel","version":"1","version":"2","transport":"remote_http"}"#,
            r#"{"connector":"vercel","version":"1","transport":"local_stdio","command":"anything"}"#]{
            assert!(matches!(manifest(raw.as_bytes()),Err(Failure::Invalid)));
        }
        assert!(matches!(manifest(&vec![0;MAX_MANIFEST+1]),Err(Failure::Limit)));
    }
    #[test]fn exact_bytes_bind_manifest_review()->Result<(),Failure>{
        let a=m("1")?;let b=manifest(b" {\"connector\":\"vercel\",\"version\":\"1\",\"transport\":\"remote_http\"}")?;
        assert_ne!(a.manifest_sha256,b.manifest_sha256);Ok(())
    }
    #[test]fn gateway_checks_identity_expiry_and_unknown_capability()->Result<(),Failure>{
        let v=wire();let r=review(&v,10)?;
        assert_eq!(r.gate,Gate::ContractPass(gateway::Harness::Provider));assert_eq!(r.unknown,15);
        assert_eq!(review(&v,90)?.gate,Gate::ContractRejected(gateway::Error::Expired));
        let mut v=wire();v["profile"]["scope"]["workspace"]="other".into();
        assert_eq!(review(&v,10)?.gate,Gate::ContractRejected(gateway::Error::Scope));
        let mut v=wire();v["negotiated"]["capabilities"]=serde_json::json!({});
        assert_eq!(review(&v,10)?.gate,Gate::ContractRejected(gateway::Error::Unsupported));Ok(())
    }
    #[test]fn billing_policy_and_extra_fields_fail_closed()->Result<(),Failure>{
        let mut v=wire();v["profile"]["billing"]="api".into();
        assert_eq!(review(&v,10)?.gate,Gate::PolicyBlocked);
        v["profile"]["token"]="not-permitted".into();assert!(matches!(review(&v,10),Err(Failure::Invalid)));Ok(())
    }
    #[test]fn metadata_update_rollback_remove_and_stale_controls()->Result<(),Failure>{
        let mut v=View::default();v.configure(config().map_err(|_|Failure::Io)?);
        assert!(v.action(Panel::Studio,Command::Apply).is_none());
        let first=m("1")?;let hash=first.manifest_sha256;v.result=Some((Panel::Studio,Ok(Review::Manifest(first))));
        assert_eq!(v.apply(Panel::Providers,0,Command::Apply).0,false);
        assert!(v.apply(Panel::Studio,0,Command::Apply).0);
        assert!(!v.apply(Panel::Studio,0,Command::Apply).0);
        assert_eq!(v.installed("vercel").map(|m|m.manifest_sha256),Some(hash));
        v.result=Some((Panel::Studio,Ok(Review::Manifest(m("2")?))));
        assert!(v.apply(Panel::Studio,v.revision,Command::Apply).0);
        assert_eq!(v.installed("vercel").map(|m|m.version.as_str()),Some("2"));
        assert!(v.apply(Panel::Studio,v.revision,Command::Rollback).0);
        assert_eq!(v.installed("vercel").map(|m|m.manifest_sha256),Some(hash));
        assert!(v.action(Panel::Studio,Command::Rollback).is_none());
        assert!(v.apply(Panel::Studio,v.revision,Command::Remove).0);assert!(v.installed("vercel").is_none());Ok(())
    }
    #[test]fn navigation_cancels_and_drains_late_result()->Result<(),Failure>{
        let mut v=View::default();v.configure(config().map_err(|_|Failure::Io)?);
        let(tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Studio,cancel:Arc::clone(&cancel),rx});
        v.navigate(Panel::Studio,Panel::Providers);assert!(cancel.load(Ordering::Acquire));
        assert!(v.action(Panel::Providers,Command::Read).is_none());
        tx.send(Ok(Review::Manifest(m("1")?))).map_err(|_|Failure::Io)?;
        assert!(v.apply(Panel::Providers,v.revision,Command::Poll).0);
        assert!(v.result.is_none());assert!(v.pending.is_none());assert!(v.manager.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn database_controls_only_read_poll_cancel_and_cancelled_result_is_discarded()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        for p in [Panel::Chat,Panel::Library,Panel::Settings,Panel::Providers]{
            assert!(v.visible(p));assert_eq!(v.controls(p).len(),3);
            assert!(v.action(p,Command::Read).is_some());assert!(v.action(p,Command::Apply).is_none());
        }
        assert!(!v.visible(Panel::Studio));
        let(tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Chat,cancel:Arc::clone(&cancel),rx});
        v.navigate(Panel::Chat,Panel::Library);
        assert!(cancel.load(Ordering::Acquire));
        assert!(tx.send(Err(Failure::Io)).is_ok());
        assert!(v.apply(Panel::Library,v.revision,Command::Poll).0);assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn canonical_account_selection_is_snapshot_scoped_and_never_activates()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,ProviderAccountPage,ProviderAccountSummary,ProviderAccountKey,ProviderKind,BillingKind};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{return Err(io::Error::other("missing configuration"));};
        let mut v=View::default();v.configure_db(config);
        assert!(v.action(Panel::Providers,Command::ProviderNext).is_none());
        let records=vec![
            ProviderAccountSummary{key:ProviderAccountKey{id:"codex-a".into(),epoch:1},provider:ProviderKind::Codex,billing:BillingKind::Subscription,bound_ms:1,revoked_ms:Some(2)},
            ProviderAccountSummary{key:ProviderAccountKey{id:"claude-b".into(),epoch:1},provider:ProviderKind::Claude,billing:BillingKind::Subscription,bound_ms:1,revoked_ms:None}];
        v.result=Some((Panel::Providers,Ok(Review::Database(OfflineSnapshot::Providers{
            accounts:ProviderAccountPage{records,next:None},sessions:vec![],more_sessions:false,observed_ms:3}))));
        assert!(v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(!v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(v.action(Panel::Providers,Command::CredentialsInspect).is_some());
        let exact=v.exact_request(Panel::Providers).expect("selected account");
        assert_eq!(exact.after_epoch,1);
        assert!(!v.apply(Panel::Providers,0,Command::CredentialsInspect).0);
        assert!(v.lines(Panel::Providers,Locale::En).iter().any(|r|r.contains("Selected account: codex-a")));
        assert!(v.apply(Panel::Providers,v.revision,Command::ProviderNext).0);
        assert!(v.lines(Panel::Providers,Locale::En).iter().any(|r|r.contains("Selected account: claude-b")));
        assert!(v.action(Panel::Providers,Command::ProviderNext).is_none());
        assert!(v.action(Panel::Providers,Command::Apply).is_none());
        assert!(v.action(Panel::Providers,Command::Remove).is_none());
        v.navigate(Panel::Providers,Panel::Library);
        assert!(v.provider_selected.is_none());assert!(v.action(Panel::Providers,Command::ProviderNext).is_none());
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    #[test]fn live_auth_controls_reject_stale_snapshot_and_do_not_replay()->io::Result<()>{
        use ai_ipc::provider_auth::{self as wire,Reply,Phase,Code,Step};
        let dir=tempfile::tempdir()?;
        let mut v=View::default();v.configure_auth(dir.path().to_owned());
        assert!(v.action(Panel::Providers,Command::Read).is_some());
        assert!(v.action(Panel::Providers,Command::AuthPropose(4)).is_none());
        let reply=Reply{version:wire::VERSION,sequence:1,code:Code::Ok as i32,attempt:"a".into(),
            account:"codex-a".into(),revision:2,phase:Phase::BrowserReady as i32,
            allowed:vec![Step::OpenBrowser as i32],..Default::default()};
        v.result=Some((Panel::Providers,Ok(Review::Auth(reply))));
        assert!(v.action(Panel::Providers,Command::AuthPropose(4)).is_some());
        assert!(v.action(Panel::Providers,Command::AuthPropose(3)).is_none());
        assert!(v.action(Panel::Studio,Command::AuthPropose(4)).is_none());
        assert!(v.action(Panel::Providers,Command::AuthWithdraw(4)).is_none());
        assert!(v.apply(Panel::Providers,0,Command::Cancel).0);
        assert!(v.action(Panel::Providers,Command::AuthPropose(4)).is_none());
        assert!(!v.apply(Panel::Providers,0,Command::AuthPropose(4)).0);
        assert!(v.action(Panel::Providers,Command::Read).is_some());
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    #[test]fn live_credential_selection_and_page_are_read_only_and_revision_bound()->io::Result<()>{
        use ai_ipc::product_credentials::{self as wire,Reply,State,Account};
        let dir=tempfile::tempdir()?;
        let mut v=View::default();v.configure_credentials(dir.path().to_owned());
        assert!(v.action(Panel::Providers,Command::Read).is_some());
        assert!(v.action(Panel::Providers,Command::AuthPropose(4)).is_none());
        let accounts=(1..=wire::PAGE_LIMIT).map(|i|Account{id:format!("codex-{i:03}"),epoch:u64::from(i),
            provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}).collect();
        v.result=Some((Panel::Providers,Ok(Review::Credentials(Reply{version:wire::VERSION,sequence:1,
            state:State::Suspended as i32,accounts,more:true,..Default::default()}))));
        assert!(v.action(Panel::Providers,Command::CredentialsNextPage).is_some());
        assert!(v.action(Panel::Providers,Command::CredentialsInspect).is_none());
        assert!(v.action(Panel::Providers,Command::Apply).is_none());
        assert!(v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(!v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(v.lines(Panel::Providers,Locale::En).iter().any(|r|r.contains("Selected account (inspection only): codex-001 / 1")));
        v.navigate(Panel::Providers,Panel::Library);
        assert!(v.provider_selected.is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsNextPage).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsInspect).is_none());
        Ok(())
    }
    #[test]fn planning_paths_independent_and_no_marketplace_actions()->io::Result<()>{
        let root=std::env::current_dir()?;
        let args=vec!["fixtures".into(),"--planning-review".into(),root.join("context").into_os_string(),"-".into()];
        let (_,Some(config))=split_planning_args(args)? else{panic!("missing config");};
        let mut view=View::default();view.configure_planning(config);
        assert!(view.visible(Panel::Context));assert!(!view.visible(Panel::Agents));assert!(!view.visible(Panel::Studio));
        assert!(view.action(Panel::Context,Command::Read).is_some());assert!(view.action(Panel::Context,Command::Apply).is_none());Ok(())
    }
    #[test]fn startup_requires_explicit_absolute_paths_and_no_duplicate_file()->io::Result<()>{
        let c=config()?;let Some(p)=c.marketplace else{panic!("missing path");};
        let args=vec!["fixtures".into(),"--service-review".into(),p.clone().into_os_string(),"-".into()];
        assert!(split_startup_args(args)?.1.is_some());
        assert!(split_startup_args(vec!["fixtures".into(),"--service-review".into(),p.clone().into_os_string(),p.into_os_string()]).is_err());
        assert!(split_startup_args(vec!["fixtures".into(),"--service-review".into(),"relative".into(),"-".into()]).is_err());Ok(())
    }
}
