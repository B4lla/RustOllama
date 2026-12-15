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
impl Config{
    fn path(&self,p:Panel)->Option<&PathBuf>{match p{
Panel::Studio=>self.marketplace.as_ref(),Panel::Providers=>self.provider.as_ref(),_=>None}}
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
enum Review{Manifest(Manifest),Provider(ProviderReview),Context(crate::planning_review::ContextReview),Agents(crate::planning_review::AgentReview),
    #[cfg(all(target_os="linux",feature="offline-db"))]
    Database(ai_persistence::OfflineSnapshot),
    #[cfg(all(target_os="linux",feature="offline-db"))]
    FileMappings(Vec<crate::db_review::FileBinding>),
    #[cfg(all(target_os="linux",feature="offline-db"))]
    FileActivation{binding:crate::db_review::FileBinding,observed:std::time::Instant},
}
struct Pending{panel:Panel,cancel:Arc<AtomicBool>,rx:Receiver<Result<Review,Failure>>}
#[cfg(all(target_os="linux",feature="offline-db"))]
enum CatalogChoice{Chat(ConversationId),Workspace(WorkspaceId),Project(ProjectId)}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Command{Read,Poll,Cancel,Apply,Select(u8),Rollback,Remove,HistoryPrevious,HistoryNext,ApplyAppearance,ConversationCatalog,WorkspaceCatalog,ProjectCatalog,CatalogFirst,CatalogNext,CatalogPickPrevious,CatalogPickNext,CatalogOpen,CatalogExit,ClearProject,CatalogPrevious,MessageOpen,MessageClose,MessagePrevious,MessageNext,BodyPrevious,BodyNext,PrepareChat,PrepareWorkspace,PrepareProject,PrepareBinding,ConfirmWrite,DiscardWrite,PollWrite,PrepareDeleteChat,PrepareRetire,PrepareThemeLight,PrepareThemeDark,PrepareThemeSystem,PrepareEnglish,PrepareSpanish,PrepareClearTheme,PrepareClearLanguage,PrepareMessage(u64),MessageMarkdown,MessageSource,PrepareReuse{draft:u64,quote:bool},ConfirmReuse(u64),DiscardReuse,ActivateFiles,VerifyFiles,DeactivateFiles,RecheckActiveFiles,PollActiveFiles,ReadMappings,ApplyMappings,DiscardMappings,MappingPrevious,MappingNext,RemoveMapping,RestrictMapping,SaveMappings,EditMappings,ReviewMappingDraft}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Notice{Failed,MetadataChanged}
#[cfg(all(target_os="linux",feature="offline-db"))]
const ACTIVE_SCOPE_TTL:std::time::Duration=std::time::Duration::from_secs(120);
#[cfg(all(target_os="linux",feature="offline-db"))]
const ACTIVE_SCOPE_RENEW:std::time::Duration=std::time::Duration::from_secs(60);
#[cfg(all(target_os="linux",feature="offline-db"))]
const ACTIVE_SCOPE_RETRY:std::time::Duration=std::time::Duration::from_secs(15);
#[cfg(all(target_os="linux",feature="offline-db"))]
struct ActiveFiles{
    binding:crate::db_review::FileBinding,chat:Option<ConversationId>,
    observed:std::time::Instant,pending:Option<Receiver<Result<std::time::Instant,Failure>>>,
    failed:Option<Failure>,revoked:bool,last_attempt:std::time::Instant,
    effect_blocked:Arc<AtomicBool>,effect_revoked:Arc<AtomicBool>,
}
#[cfg(all(target_os="linux",feature="offline-db"))]
impl ActiveFiles{
    fn revoked(&self)->bool{self.revoked||self.effect_revoked.load(Ordering::Acquire)}
    fn current(&self)->bool{!self.revoked()&&!self.effect_blocked.load(Ordering::Acquire)&&self.failed.is_none()&&self.pending.is_none()&&self.observed.elapsed()<ACTIVE_SCOPE_TTL}
    fn due(&self)->bool{!self.revoked()&&self.pending.is_none()&&if self.failed.is_some()||self.effect_blocked.load(Ordering::Acquire){self.last_attempt.elapsed()>=ACTIVE_SCOPE_RETRY}else{self.observed.elapsed()>=ACTIVE_SCOPE_RENEW}}
}
#[derive(Default)]
pub(crate) struct View{
    config:Option<Config>,planning:Option<PlanningConfig>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    db:Option<crate::db_review::Config>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    file_bindings:Vec<crate::db_review::FileBinding>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    active_files:Option<ActiveFiles>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_source:Option<crate::db_review::MappingSource>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_write_lab:bool,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_edit_lab:bool,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_draft:Option<String>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_before:Option<Vec<crate::db_review::FileBinding>>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_index:usize,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_pending:Option<Receiver<Result<Vec<crate::db_review::FileBinding>,Failure>>>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    mapping_receipt:Option<bool>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    history_pages:Vec<u64>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    appearance_consumed:bool,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    catalog:Option<ai_persistence::OfflineRequest>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    catalog_index:usize,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    catalog_back:Vec<ai_persistence::OfflineRequest>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    message:Option<(usize,usize)>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    markdown:bool,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    reuse_plan:Option<(u64,bool,String)>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    write_plan:Option<(Panel,ai_persistence::OfflineMutation)>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    write_pending:Option<(ai_persistence::OfflineMutation,Receiver<Result<(),Failure>>)>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    write_receipt:Option<(ai_persistence::OfflineMutation,Result<(),Failure>)>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    draft_revision:Option<u64>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    saved_draft_revision:Option<u64>,
    revision:u64,pending:Option<Pending>,result:Option<(Panel,Result<Review,Failure>)>,
    manager:Option<ConnectorManager>,previous:BTreeMap<String,Manifest>,selected:Option<u8>,
}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn seed(slot:u8)->Option<&'static str>{connectors::INITIAL_CATALOG.get(usize::from(slot)).copied()}
impl View{
    pub(crate) fn configure(&mut self,c:Config){self.config=Some(c);}
    pub(crate) fn configure_planning(&mut self,c:PlanningConfig){self.planning=Some(c);}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn configure_db(&mut self,c:crate::db_review::Config){self.db=Some(c);self.history_pages.clear();self.catalog=None;self.catalog_index=0;self.catalog_back.clear();self.message=None;self.markdown=false;self.reuse_plan=None;}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn configure_files(&mut self,bindings:Vec<crate::db_review::FileBinding>){self.file_bindings=bindings;}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn configure_mapping_source(&mut self,source:crate::db_review::MappingSource){self.mapping_source=Some(source);}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn enable_mapping_write_lab(&mut self){self.mapping_write_lab=true;}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn enable_mapping_edit_lab(&mut self){self.mapping_write_lab=true;self.mapping_edit_lab=true;}
    pub(crate) fn mapping_input_token(&self,p:Panel)->Option<u64>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        { (p==Panel::Library&&self.mapping_edit_lab&&self.mapping_draft.is_some()&&self.pending.is_none()&&self.revision<u64::MAX).then_some(self.revision) }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;None}
    }
    pub(crate) fn mapping_input(&self,p:Panel)->String{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.mapping_input_token(p).is_some(){if let Some(d)=&self.mapping_draft{return format!("{} bytes · {}",d.len(),crate::git_capture::escaped(d.as_bytes(),4096));}}
        let _=p;String::new()
    }
    pub(crate) fn mapping_key(&mut self,p:Panel,revision:u64,key:crate::Key<'_>)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if self.mapping_input_token(p)!=Some(revision){return false;}
            let Some(mut draft)=self.mapping_draft.clone()else{return false;};
            match key{
                crate::Key::Insert(text)|crate::Key::Paste(text)=>{
                    if text.is_empty()||draft.len().saturating_add(text.len())>64*1024||text.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t')){return false;}
                    draft.push_str(text);
                }
                crate::Key::Enter=>{if draft.len()>=64*1024{return false;}draft.push('\n');}
                crate::Key::Backspace=>{if draft.pop().is_none(){return false;}}
                _=>return false,
            }
            if !self.advance(){return false;}self.mapping_draft=Some(draft);true
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,revision,key);false}
    }
    fn mappings_enabled(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if p!=Panel::Library||self.mapping_source.is_none()||self.pending.is_some()||self.write_plan.is_some()||self.write_pending.is_some()||self.reuse_plan.is_some(){return false;}
            if self.mapping_pending.is_some(){return c==Command::PollWrite;}
            if let Some(d)=&self.mapping_draft{return c==Command::DiscardMappings||(c==Command::ReviewMappingDraft&&!d.is_empty());}
            let reviewed=match &self.result{Some((Panel::Library,Ok(Review::FileMappings(b))))=>Some(b),_=>None};
            match c{
                Command::ReadMappings=>reviewed.is_none(),
                Command::EditMappings=>self.mapping_edit_lab&&reviewed.is_some()&&self.mapping_before.is_none(),
                Command::ApplyMappings=>reviewed.is_some()&&self.mapping_before.is_none(),
                Command::DiscardMappings=>reviewed.is_some(),
                Command::MappingPrevious=>self.mapping_write_lab&&reviewed.is_some()&&self.mapping_index>0,
                Command::MappingNext=>self.mapping_write_lab&&reviewed.is_some_and(|b|self.mapping_index+1<b.len()),
                Command::RemoveMapping=>self.mapping_write_lab&&reviewed.is_some_and(|b|self.mapping_index<b.len()),
                Command::RestrictMapping=>self.mapping_write_lab&&reviewed.and_then(|b|b.get(self.mapping_index)).is_some_and(|b|b.write_lab),
                Command::SaveMappings=>self.mapping_write_lab&&reviewed.is_some_and(|b|self.mapping_before.as_ref().is_some_and(|old|old!=b)),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    fn mapping_apply(&mut self,p:Panel,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            match c{
                Command::ReadMappings=>{
                    let source=self.mapping_source.clone()?;
                    self.result=None;self.catalog=None;self.catalog_index=0;self.catalog_back.clear();self.mapping_before=None;self.mapping_index=0;
                    let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
                    let(tx,rx)=mpsc::sync_channel(1);
                    let worker=std::thread::Builder::new().name("rust-ai-mapping-review".into()).spawn(move||{let _=tx.send(source.read(&flag).map(Review::FileMappings));});
                    if worker.is_err(){self.result=Some((p,Err(Failure::Io)));return Some(Notice::Failed);}
                    self.pending=Some(Pending{panel:p,cancel,rx});None
                }
                Command::ApplyMappings=>{
                    let Some((Panel::Library,Ok(Review::FileMappings(bindings))))=self.result.take()else{return Some(Notice::Failed);};
                    self.file_bindings=bindings;None
                }
                Command::DiscardMappings=>{self.result=None;self.mapping_before=None;self.mapping_draft=None;self.mapping_index=0;None}
                Command::EditMappings=>{
                    let Some((Panel::Library,Ok(Review::FileMappings(bindings))))=&self.result else{return Some(Notice::Failed);};
                    self.mapping_before=Some(bindings.clone());self.mapping_draft=Some(String::new());None
                }
                Command::ReviewMappingDraft=>{
                    let source=self.mapping_source.clone()?;let draft=self.mapping_draft.take()?;
                    self.result=None;self.mapping_index=0;
                    let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);let(tx,rx)=mpsc::sync_channel(1);
                    let worker=std::thread::Builder::new().name("rust-ai-mapping-edit-review".into()).spawn(move||{let _=tx.send(source.review_text(&draft,&flag).map(Review::FileMappings));});
                    if worker.is_err(){self.mapping_before=None;self.result=Some((p,Err(Failure::Io)));return Some(Notice::Failed);}
                    self.pending=Some(Pending{panel:p,cancel,rx});None
                }
                Command::MappingPrevious=>{self.mapping_index=self.mapping_index.saturating_sub(1);None}
                Command::MappingNext=>{self.mapping_index+=1;None}
                Command::RemoveMapping|Command::RestrictMapping=>{
                    let Some((Panel::Library,Ok(Review::FileMappings(bindings))))=&mut self.result else{return Some(Notice::Failed);};
                    if self.mapping_before.is_none(){self.mapping_before=Some(bindings.clone());}
                    if c==Command::RemoveMapping{bindings.remove(self.mapping_index);self.mapping_index=self.mapping_index.min(bindings.len().saturating_sub(1));}
                    else{bindings[self.mapping_index].write_lab=false;}
                    None
                }
                Command::SaveMappings=>{
                    let source=self.mapping_source.clone()?;let before=self.mapping_before.take()?;let edit=self.mapping_edit_lab;
                    let Some((Panel::Library,Ok(Review::FileMappings(after))))=self.result.take()else{return Some(Notice::Failed);};
                    self.mapping_receipt=None;
                    let(tx,rx)=mpsc::sync_channel(1);
                    let worker=std::thread::Builder::new().name("rust-ai-mapping-write".into()).spawn(move||{let _=tx.send(if edit{source.save_reviewed(&before,&after,true)}else{source.save_restrictions(&before,&after)});});
                    if worker.is_err(){self.mapping_receipt=Some(false);self.file_bindings.clear();return Some(Notice::Failed);}
                    self.mapping_pending=Some(rx);None
                }
                Command::PollWrite=>{
                    let result=match self.mapping_pending.as_ref()?.try_recv(){Err(TryRecvError::Empty)=>return None,Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
                    self.mapping_pending=None;self.mapping_index=0;
                    match result{Ok(b)=>{self.file_bindings=b;self.mapping_receipt=Some(true);None},Err(e)=>{self.file_bindings.clear();self.mapping_receipt=Some(false);self.result=Some((p,Err(e)));Some(Notice::Failed)}}
                }
                _=>None,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn file_binding(&self,p:Panel)->Option<&crate::db_review::FileBinding>{
        if let Some((origin,Ok(Review::FileActivation{binding,observed})))=&self.result{
            return (*origin==p&&observed.elapsed()<std::time::Duration::from_secs(30)&&self.file_bindings.contains(binding)).then_some(binding);
        }
        self.candidate_file_binding(p)
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn candidate_file_binding(&self,p:Panel)->Option<&crate::db_review::FileBinding>{
        if self.pending.is_some()||self.write_plan.is_some()||self.write_pending.is_some()||self.reuse_plan.is_some(){return None;}
        if p==Panel::Chat{
            if self.catalog.is_some(){return None;}
            let Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{chat,project:Some(project),..}))))=&self.result else{return None;};
            if self.db.as_ref()?.chat()!=chat{return None;}
            return self.file_bindings.iter().find(|b|b.workspace==project.workspace&&b.project.as_ref()==Some(&project.project));
        }
        if p!=Panel::Library{return None;}
        match self.catalog_candidate(p)?{
            CatalogChoice::Workspace(w)=>self.file_bindings.iter().find(|b|b.workspace==w&&b.project.is_none()),
            CatalogChoice::Project(project)=>{
                let workspace=self.db.as_ref()?.workspace();
                self.file_bindings.iter().find(|b|&b.workspace==workspace&&b.project.as_ref()==Some(&project))
            }
            CatalogChoice::Chat(_)=>None,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn activate_files(&mut self,p:Panel,revision:u64)->Option<crate::db_review::FileBinding>{
        let command=Command::ActivateFiles;
        if self.action(p,command)!=Some(Action::ServiceReview{panel:p,revision,command}){return None;}
        let binding=self.file_binding(p)?.clone();
        let Some((origin,Ok(Review::FileActivation{observed,..})))=&self.result else{return None;};
        if *origin!=p||self.active_files.is_some(){return None;}let observed=*observed;
        if !self.advance(){return None;}
        let db=self.db.as_mut()?;
        let chat=(p==Panel::Chat).then(||db.chat().clone());
        self.active_files=Some(ActiveFiles{binding:binding.clone(),chat,observed,pending:None,failed:None,revoked:false,last_attempt:observed,effect_blocked:Arc::new(AtomicBool::new(false)),effect_revoked:Arc::new(AtomicBool::new(false))});
        db.select_workspace(binding.workspace.clone());
        if let Some(project)=&binding.project{db.select_project(project.clone());}
        self.catalog=None;self.catalog_index=0;self.catalog_back.clear();self.result=None;
        Some(binding)
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn deactivate_files(&mut self,p:Panel,revision:u64)->bool{
        if self.action(p,Command::DeactivateFiles)!=Some(Action::ServiceReview{panel:p,revision,command:Command::DeactivateFiles})||!self.advance(){return false;}
        self.active_files=None;true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn mapped_current(&self)->bool{self.active_files.as_ref().is_some_and(ActiveFiles::current)}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn operation_scope(&self)->Option<crate::db_review::OperationScope>{
        let a=self.active_files.as_ref()?;if !a.current(){return None;}
        Some(crate::db_review::OperationScope{directory:self.db.as_ref()?.path().clone(),binding:a.binding.clone(),chat:a.chat.clone(),source:self.mapping_source.clone(),observed:a.observed,blocked:Arc::clone(&a.effect_blocked),revoked:Arc::clone(&a.effect_revoked)})
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_scope_requires_stop(&self)->bool{
        self.active_files.as_ref().is_some_and(|a|a.revoked()||a.effect_blocked.load(Ordering::Acquire)||a.failed.is_some()||a.observed.elapsed()>=ACTIVE_SCOPE_TTL)
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_check_delay(&self)->Option<std::time::Duration>{
        let a=self.active_files.as_ref()?;
        if a.revoked(){return Some(std::time::Duration::from_secs(2));}
        if a.pending.is_some(){return Some(std::time::Duration::from_millis(250));}
        let due=if a.failed.is_some()||a.effect_blocked.load(Ordering::Acquire){ACTIVE_SCOPE_RETRY.saturating_sub(a.last_attempt.elapsed())}else{ACTIVE_SCOPE_RENEW.saturating_sub(a.observed.elapsed())};
        Some(due.max(std::time::Duration::from_millis(250)).min(std::time::Duration::from_secs(5)))
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_check_tick(&mut self,p:Panel,allow_start:bool)->(bool,Option<Notice>){
        let Some(a)=&self.active_files else{return (false,None);};
        let c=if a.pending.is_some(){Command::PollActiveFiles}else if allow_start&&a.due(){Command::RecheckActiveFiles}else{return (false,None);};
        if self.active_check_action(p,c).is_none(){return (false,None);}
        self.apply_active_check(p,self.revision,c)
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn mapped_revoked(&self)->bool{self.active_files.as_ref().is_some_and(ActiveFiles::revoked)}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_check_pending(&self)->bool{self.active_files.as_ref().is_some_and(|a|a.pending.is_some())}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn forget_active_files(&mut self){self.active_files=None;let _=self.advance();}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn active_check_action(&self,p:Panel,c:Command)->Option<Action>{
        let a=self.active_files.as_ref()?;
        if self.revision==u64::MAX||!match c{
            Command::RecheckActiveFiles=>!a.revoked()&&a.pending.is_none()&&self.pending.is_none()&&self.write_pending.is_none()&&self.write_plan.is_none(),
            Command::PollActiveFiles=>a.pending.is_some(),
            _=>false,
        }{return None;}
        Some(Action::ServiceReview{panel:p,revision:self.revision,command:c})
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_check_controls(&self,p:Panel)->Vec<ControlSpec>{
        if self.active_files.is_none(){return Vec::new();}
        [("active-files-recheck",Text::OfflineRecheckActiveFiles,Command::RecheckActiveFiles),
         ("active-files-poll",Text::OfflinePollActiveFiles,Command::PollActiveFiles)].into_iter().map(|(id,label,c)|ControlSpec{id,label,action:self.active_check_action(p,c),selected:false}).collect()
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn active_check_lines(&self,l:Locale)->Vec<String>{
        let Some(a)=&self.active_files else{return Vec::new();};
        let state=if a.revoked(){tr(l,"Scope revoked; resolve retained drafts/receipts and disconnect. No new disk or Git operations.","Ámbito revocado; resuelve borradores/recibos retenidos y desconecta. Sin nuevas operaciones de disco o Git.")}
            else if a.pending.is_some(){tr(l,"Rechecking scope; new operations suspended.","Revalidando ámbito; nuevas operaciones suspendidas.")}
            else if a.failed.is_some()||a.effect_blocked.load(Ordering::Acquire){tr(l,"Scope check unavailable; recheck before further operations.","Comprobación de ámbito no disponible; revalida antes de continuar.")}
            else if a.current(){tr(l,"Recent local scope check; automatic renewal before expiry.","Comprobación local reciente; renovación automática antes de caducar.")}
            else{tr(l,"Scope check expired; recheck before further operations.","Comprobación de ámbito caducada; revalida antes de continuar.")};
        vec![format!("{} · {state}",a.binding.label())]
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn apply_active_check(&mut self,p:Panel,revision:u64,c:Command)->(bool,Option<Notice>){
        if self.active_check_action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c}){return (false,None);}
        // Empty polls do not churn unrelated revision-bound controls.
        if c==Command::PollActiveFiles{
            let Some(a)=self.active_files.as_mut()else{return (false,None);};let Some(rx)=&a.pending else{return (false,None);};
            let result=match rx.try_recv(){Err(TryRecvError::Empty)=>return (false,None),Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
            a.pending=None;
            let notice=match result{
                Ok(start)=>{a.observed=start;a.failed=None;a.effect_blocked.store(false,Ordering::Release);None},
                Err(f)=>{a.last_attempt=std::time::Instant::now();a.failed=Some(f);a.revoked|=matches!(f,Failure::Invalid|Failure::Changed|Failure::UnsafeFile);Some(Notice::Failed)},
            };let _=self.advance();return (true,notice);
        }
        if !self.advance(){return (false,None);}
        let Some(a)=self.active_files.as_mut()else{return (false,None);};
        match c{
            Command::RecheckActiveFiles=>{
                let Some(db)=self.db.as_ref()else{return (false,None);};
                let dir=db.path().clone();let binding=a.binding.clone();let chat=a.chat.clone();let source=self.mapping_source.clone();
                a.last_attempt=std::time::Instant::now();let(tx,rx)=mpsc::sync_channel(1);
                let worker=std::thread::Builder::new().name("rust-ai-active-scope".into()).spawn(move||{
                    let start=std::time::Instant::now();
                    let _=tx.send(crate::db_review::verify_activation(&dir,binding,chat,source,&AtomicBool::new(false)).map(|_|start));
                });
                if worker.is_err(){a.failed=Some(Failure::Io);return (true,Some(Notice::Failed));}
                a.pending=Some(rx);(true,None)
            }
            _=>(false,None),
        }
    }
    fn can_deactivate_files(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.database_panel(p)&&matches!(p,Panel::Chat|Panel::Library)&&self.pending.is_none()&&
            self.write_pending.is_none()&&self.write_plan.is_none()&&self.reuse_plan.is_none()&&!self.active_check_pending()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn changes_mapped_scope(&self,p:Panel,c:Command)->bool{
        if self.changes_chat_scope(p,c){return true;}
        if p!=Panel::Library{return false;}
        match c{
            Command::CatalogOpen|Command::ClearProject|Command::PrepareWorkspace|Command::PrepareProject|Command::PrepareRetire=>true,
            Command::ConfirmWrite=>matches!(&self.write_plan,Some((Panel::Library,ai_persistence::OfflineMutation::CreateWorkspace{..}|ai_persistence::OfflineMutation::CreateProject{..}|ai_persistence::OfflineMutation::RetireWorkspace{..}|ai_persistence::OfflineMutation::RetireProject{..}))),
            _=>false,
        }
    }
    fn verify_files(&mut self,p:Panel)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            let binding=self.candidate_file_binding(p)?.clone();let db=self.db.as_ref()?;let dir=db.path().clone();
            let chat=(p==Panel::Chat).then(||db.chat().clone());let source=self.mapping_source.clone();
            self.result=None;self.catalog=None;self.catalog_index=0;self.catalog_back.clear();self.message=None;self.markdown=false;
            let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);let(tx,rx)=mpsc::sync_channel(1);
            let worker=std::thread::Builder::new().name("rust-ai-mapping-activation".into()).spawn(move||{
                let observed=std::time::Instant::now();let result=crate::db_review::verify_activation(&dir,binding,chat,source,&flag).map(|binding|Review::FileActivation{binding,observed});let _=tx.send(result);
            });
            if worker.is_err(){self.result=Some((p,Err(Failure::Io)));return Some(Notice::Failed);}
            self.pending=Some(Pending{panel:p,cancel,rx});None
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;None}
    }
    fn verify_files_enabled(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.active_files.is_none()&&self.candidate_file_binding(p).is_some()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;false}
    }
    fn files_enabled(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {matches!(&self.result,Some((origin,Ok(Review::FileActivation{..}))) if *origin==p)&&self.file_binding(p).is_some()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;false}
    }
    pub(crate) fn offline_chat_configured(&self)->bool{self.database_panel(Panel::Chat)}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn selected_chat_id(&self)->Option<ConversationId>{Some(self.db.as_ref()?.chat().clone())}
    pub(crate) fn offline_composer_generation(&self,p:Panel)->Option<u64>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if p!=Panel::Chat||self.pending.is_some()||self.catalog.is_some()||self.write_pending.is_some()||self.revision==u64::MAX{return None;}
            // Keep the text editor available for a reviewed append and reuse, but
            // never enable it while another database mutation is being reviewed.
            if self.write_plan.as_ref().is_some_and(|(_,op)|!matches!(op,ai_persistence::OfflineMutation::AppendUserMessage{..})){return None;}
            match &self.result{
                Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{chat,..}))))
                    if self.db.as_ref().is_some_and(|db|db.chat()==chat)=>Some(self.revision),
                _=>None,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn changes_chat_scope(&self,p:Panel,c:Command)->bool{
        if p!=Panel::Chat||!self.offline_chat_configured(){return false;}
        match c{
            Command::CatalogOpen=>matches!(self.catalog_candidate(p),Some(CatalogChoice::Chat(id)) if self.db.as_ref().is_some_and(|db|db.chat()!=&id)),
            Command::PrepareChat|Command::PrepareDeleteChat=>true,
            Command::ConfirmWrite=>matches!(&self.write_plan,Some((Panel::Chat,ai_persistence::OfflineMutation::CreateChat{..}|ai_persistence::OfflineMutation::DeleteChat{..}))),
            _=>false,
        }
    }
    pub(crate) fn database_write_in_flight(&self)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.write_pending.is_some()||self.mapping_pending.is_some()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {false}
    }
    fn database_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        { self.db.is_some() && crate::db_review::supports(p) }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        { let _=p;false }
    }
    fn path(&self,p:Panel)->Option<&PathBuf>{match p{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        Panel::Chat|Panel::Library|Panel::Settings=>Some(self.db.as_ref()?.path()),
        Panel::Context=>self.planning.as_ref()?.context.as_ref(),Panel::Agents=>self.planning.as_ref()?.agents.as_ref(),
        _=>self.config.as_ref()?.path(p)}}
    pub(crate) fn visible(&self,p:Panel)->bool{self.path(p).is_some()}
    fn installed(&self,id:&str)->Option<&Manifest>{self.manager.as_ref()?.installed().find(|m|m.connector==id)}
    fn selected_id(&self)->Option<&'static str>{seed(self.selected?)}
    fn advance(&mut self)->bool{if let Some(n)=self.revision.checked_add(1){self.revision=n;true}else{false}}
    pub(crate) fn navigate(&mut self,from:Panel,to:Panel){
        if from==to||!self.visible(from){return;}
        if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}
        self.result=None;
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.write_plan=None;if self.write_pending.is_none(){self.draft_revision=None;}if from==Panel::Chat{self.history_pages.clear();}self.catalog=None;self.catalog_index=0;self.catalog_back.clear();self.message=None;self.markdown=false;self.reuse_plan=None;self.mapping_before=None;self.mapping_draft=None;self.mapping_index=0;}
        let _=self.advance();
    }
    // A next cursor must originate in the current successful, bounded database page.
    // Previous navigation uses only previously requested cursors, never sequence arithmetic.
    fn history_target(&self,p:Panel,next:bool)->Option<u64>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if p!=Panel::Chat||!self.database_panel(p)||self.pending.is_some()||self.catalog.is_some(){return None;}
            if !next{return self.history_pages.len().checked_sub(2).and_then(|i|self.history_pages.get(i)).copied();}
            let Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{after,messages,..}))))=&self.result else{return None;};
            if self.history_pages.last().is_some_and(|cursor|cursor!=after)||messages.len()!=4{return None;}
            let last=messages.last()?.sequence;
            (last>*after&&last<i64::MAX as u64).then_some(last)
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,next);None}
    }
    fn move_history(&mut self,p:Panel,next:bool)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            let target=self.history_target(p,next)?;
            if next{
                if self.history_pages.is_empty(){
                    let Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{after,..}))))=&self.result else{return None;};
                    self.history_pages.push(*after);
                }
                // Bound retained cursor history; forward reading is still available.
                if self.history_pages.len()>=128{self.history_pages.remove(0);}
                self.history_pages.push(target);
            }else{self.history_pages.pop();}
            self.read(p)
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,next);None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn catalog_snapshot(&self,p:Panel)->Option<&ai_persistence::OfflineSnapshot>{
        if self.catalog.is_none()||self.pending.is_some(){return None;}
        match &self.result{Some((origin,Ok(Review::Database(snapshot)))) if *origin==p=>Some(snapshot),_=>None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn catalog_len(&self,p:Panel)->usize{
        use ai_persistence::OfflineSnapshot as S;
        match self.catalog_snapshot(p){
            Some(S::ConversationCatalog{records,..})=>records.len(),
            Some(S::WorkspaceCatalog{records,..})=>records.len(),
            Some(S::ProjectCatalog{records,..})=>records.len(),_=>0,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn catalog_next(&self,p:Panel)->Option<ai_persistence::OfflineRequest>{
        use ai_persistence::{OfflineSnapshot as S,OfflineRequest as R};
        match self.catalog_snapshot(p)?{
            S::ConversationCatalog{after,records} if records.len()==16=>{
                let id=records.last()?.id.clone();
                if after.as_ref()==Some(&id){return None;}Some(R::ConversationCatalog{after:Some(id)})
            }
            S::WorkspaceCatalog{after,records} if records.len()==16=>{
                let id=records.last()?.id.clone();
                if after.as_ref()==Some(&id){return None;}Some(R::WorkspaceCatalog{after:Some(id)})
            }
            S::ProjectCatalog{workspace,after,records} if records.len()==16=>{
                let id=records.last()?.id.clone();
                if after.as_ref()==Some(&id){return None;}Some(R::ProjectCatalog{workspace:workspace.clone(),after:Some(id)})
            }
            _=>None,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn catalog_first(&self)->Option<ai_persistence::OfflineRequest>{
        use ai_persistence::OfflineRequest as R;
        match self.catalog.as_ref()?{
            R::ConversationCatalog{after:Some(_)}=>Some(R::ConversationCatalog{after:None}),
            R::WorkspaceCatalog{after:Some(_)}=>Some(R::WorkspaceCatalog{after:None}),
            R::ProjectCatalog{workspace,after:Some(_)}=>Some(R::ProjectCatalog{workspace:workspace.clone(),after:None}),
            _=>None,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn catalog_candidate(&self,p:Panel)->Option<CatalogChoice>{
        use ai_persistence::OfflineSnapshot as S;
        match self.catalog_snapshot(p)?{
            S::ConversationCatalog{records,..}=>Some(CatalogChoice::Chat(records.get(self.catalog_index)?.id.clone())),
            S::WorkspaceCatalog{records,..}=>{let w=records.get(self.catalog_index)?;(!w.retired).then(||CatalogChoice::Workspace(w.id.clone()))}
            S::ProjectCatalog{workspace,records,..}=>{
                let record=records.get(self.catalog_index)?;
                (!record.retired && &record.workspace==workspace && self.db.as_ref()?.workspace()==workspace)
                    .then(||CatalogChoice::Project(record.id.clone()))
            }
            _=>None,
        }
    }
    fn catalog_enabled(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if !self.database_panel(p)||self.pending.is_some(){return false;}
            match c{
                Command::ConversationCatalog=>p==Panel::Chat,
                Command::WorkspaceCatalog|Command::ProjectCatalog=>p==Panel::Library,
                Command::CatalogPrevious=>!self.catalog_back.is_empty()&&self.catalog.is_some()&&matches!(p,Panel::Chat|Panel::Library),
                Command::CatalogFirst=>self.catalog_first().is_some(),
                Command::CatalogNext=>self.catalog_next(p).is_some(),
                Command::CatalogPickPrevious=>self.catalog_index>0&&self.catalog_index<self.catalog_len(p),
                Command::CatalogPickNext=>self.catalog_index.checked_add(1).is_some_and(|i|i<self.catalog_len(p)),
                Command::CatalogOpen=>self.catalog_candidate(p).is_some(),
                Command::CatalogExit=>self.catalog.is_some(),
                Command::ClearProject=>p==Panel::Library&&self.catalog.is_none()&&self.db.as_ref().is_some_and(|c|c.project().is_some()),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    fn catalog_apply(&mut self,p:Panel,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            use ai_persistence::OfflineRequest as R;
            match c{
                Command::CatalogPickPrevious=>{self.catalog_index-=1;return None;}
                Command::CatalogPickNext=>{self.catalog_index+=1;return None;}
                Command::ConversationCatalog=>{self.catalog_back.clear();self.catalog=Some(R::ConversationCatalog{after:None});}
                Command::WorkspaceCatalog=>{self.catalog_back.clear();self.catalog=Some(R::WorkspaceCatalog{after:None});}
                Command::ProjectCatalog=>{self.catalog_back.clear();self.catalog=Some(R::ProjectCatalog{workspace:self.db.as_ref()?.workspace().clone(),after:None});}
                Command::CatalogFirst=>{self.catalog=Some(self.catalog_first()?);self.catalog_back.clear();}
                Command::CatalogPrevious=>self.catalog=Some(self.catalog_back.pop()?),
                Command::CatalogNext=>{
                    let next=self.catalog_next(p)?;
                    let current=self.catalog.as_ref()?.clone();
                    if self.catalog_back.len()>=128{self.catalog_back.remove(0);}
                    self.catalog_back.push(current);self.catalog=Some(next);
                }
                Command::CatalogExit=>{self.catalog=None;self.catalog_back.clear();}
                Command::ClearProject=>self.db.as_mut()?.clear_project(),
                Command::CatalogOpen=>{
                    let choice=self.catalog_candidate(p)?;
                    let db=self.db.as_mut()?;
                    match choice{
                        CatalogChoice::Chat(id)=>{db.select_chat(id);self.history_pages.clear();}
                        CatalogChoice::Workspace(id)=>db.select_workspace(id),
                        CatalogChoice::Project(id)=>db.select_project(id),
                    }
                    self.catalog=None;self.catalog_back.clear();
                }
                _=>return None,
            }
            self.catalog_index=0;
            self.read(p)
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn history_messages(&self,p:Panel)->Option<&[ai_persistence::HistoryMessage]>{
        if p!=Panel::Chat||self.pending.is_some()||self.catalog.is_some(){return None;}
        match &self.result{
            Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{messages,..}))))=>Some(messages),
            _=>None,
        }
    }
    fn message_enabled(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            let Some(messages)=self.history_messages(p)else{return false;};
            if c==Command::MessageOpen{return self.message.is_none()&&!messages.is_empty();}
            let Some((i,start))=self.message else{return false;};
            let Some(m)=messages.get(i)else{return false;};
            match c{
                Command::MessageClose=>true,
                Command::MessagePrevious=>i>0,
                Command::MessageNext=>i+1<messages.len(),
                Command::MessageMarkdown=>!self.markdown&&crate::db_review::message_markdown(m).is_some(),
                Command::MessageSource=>self.markdown,
                Command::BodyPrevious=>!self.markdown&&crate::db_review::body_previous(&m.body,start).is_some(),
                Command::BodyNext=>!self.markdown&&crate::db_review::body_page(&m.body,start).is_some_and(|(_,end)|end<m.body.len()),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    fn message_apply(&mut self,p:Panel,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if c==Command::MessageMarkdown{self.markdown=true;return None;}
            if c==Command::MessageSource{self.markdown=false;return None;}
            self.markdown=false;self.reuse_plan=None;
            self.message=match c{
                Command::MessageOpen=>Some((0,0)),
                Command::MessageClose=>None,
                Command::MessagePrevious=>{let (i,_)=self.message?;Some((i.checked_sub(1)?,0))},
                Command::MessageNext=>{let (i,_)=self.message?;Some((i.checked_add(1)?,0))},
                Command::BodyPrevious|Command::BodyNext=>{
                    let (i,start)=self.message?;
                    let m=self.history_messages(p)?.get(i)?;
                    let target=if c==Command::BodyPrevious{crate::db_review::body_previous(&m.body,start)?}
                        else{crate::db_review::body_page(&m.body,start)?.1};
                    Some((i,target))
                }
                _=>return None,
            };
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);}
        None
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn selected_message(&self,p:Panel)->Option<&ai_persistence::HistoryMessage>{
        self.history_messages(p)?.get(self.message?.0)
    }
    pub(crate) fn markdown_blocks(&self,p:Panel)->Vec<crate::Block>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.markdown{
            return self.selected_message(p).and_then(crate::db_review::message_markdown).unwrap_or_default();
        }
        let _=p;Vec::new()
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn reuse_candidate(&self,p:Panel,quote:bool,nonempty:bool)->Option<String>{
        if self.write_plan.is_some()||self.write_pending.is_some()||self.reuse_plan.is_some(){return None;}
        crate::db_review::reuse_message(self.selected_message(p)?,quote,nonempty)
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn reuse_control(&self,p:Panel,c:Command,label:Text,id:&'static str,valid:bool)->ControlSpec{
        ControlSpec{id,label,action:if valid{self.action(p,c)}else{None},selected:false}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn reuse_active(&self,p:Panel)->bool{p==Panel::Chat&&self.selected_message(p).is_some()}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn reuse_plan(&self)->Option<(u64,bool,&str)>{
        self.reuse_plan.as_ref().map(|(rev,quote,text)|(*rev,*quote,text.as_str()))
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn prepare_reuse(&mut self,p:Panel,revision:u64,draft:u64,quote:bool,text:String,nonempty:bool)->bool{
        let command=Command::PrepareReuse{draft,quote};
        if self.action(p,command)!=Some(Action::ServiceReview{panel:p,revision,command})||
            self.reuse_candidate(p,quote,nonempty).as_deref()!=Some(text.as_str())||!self.advance(){return false;}
        self.reuse_plan=Some((draft,quote,text));true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn take_reuse(&mut self,p:Panel,revision:u64,draft:u64)->Option<(bool,String)>{
        let command=Command::ConfirmReuse(draft);
        if self.action(p,command)!=Some(Action::ServiceReview{panel:p,revision,command})||!self.advance(){return None;}
        let (_,quote,text)=self.reuse_plan.take()?;Some((quote,text))
    }
    fn reuse_enabled(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if !self.reuse_active(p)||self.write_plan.is_some()||self.write_pending.is_some(){return false;}
            match c{
                Command::PrepareReuse{..}=>self.reuse_plan.is_none(),
                Command::ConfirmReuse(rev)=>self.reuse_plan.as_ref().is_some_and(|(draft,_,_)|*draft==rev),
                Command::DiscardReuse=>self.reuse_plan.is_some(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    fn write_enabled(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if !self.database_panel(p)||!self.db.as_ref().is_some_and(|db|db.write_lab()){return false;}
            if c==Command::PollWrite{return self.write_pending.is_some();}
            if self.pending.is_some()||self.write_pending.is_some(){return false;}
            if let Some((origin,_))=&self.write_plan{
                return *origin==p&&matches!(c,Command::ConfirmWrite|Command::DiscardWrite);
            }
            match c{
                Command::PrepareMessage(_)=>p==Panel::Chat&&matches!(&self.result,
                    Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{chat,..}))))
                    if self.db.as_ref().is_some_and(|db|db.chat()==chat)),
                Command::PrepareChat=>p==Panel::Chat,
                Command::PrepareWorkspace=>p==Panel::Library,
                Command::PrepareProject=>p==Panel::Library&&matches!(&self.result,
                    Some((Panel::Library,Ok(Review::Database(ai_persistence::OfflineSnapshot::Library{workspace,..}))))
                    if self.db.as_ref().is_some_and(|db|db.workspace()==workspace)),
                Command::PrepareBinding=>p==Panel::Chat&&matches!(&self.result,
                    Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{chat,project:None,..}))))
                    if self.db.as_ref().is_some_and(|db|db.chat()==chat&&db.project().is_some())),
                Command::PrepareDeleteChat=>p==Panel::Chat&&matches!(&self.result,
                    Some((Panel::Chat,Ok(Review::Database(ai_persistence::OfflineSnapshot::Chat{chat,..}))))
                    if self.db.as_ref().is_some_and(|db|db.chat()==chat)),
                Command::PrepareRetire=>p==Panel::Library&&matches!(self.catalog_candidate(p),Some(CatalogChoice::Workspace(_)|CatalogChoice::Project(_))),
                Command::PrepareThemeLight|Command::PrepareThemeDark|Command::PrepareThemeSystem|Command::PrepareEnglish|Command::PrepareSpanish|Command::PrepareClearTheme|Command::PrepareClearLanguage=>
                    p==Panel::Settings&&matches!(&self.result,
                        Some((Panel::Settings,Ok(Review::Database(ai_persistence::OfflineSnapshot::Preferences{scope,..}))))
                        if self.db.as_ref().is_some_and(|db|db.preference_scope()==*scope)),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn build_write_plan(&self,c:Command)->Result<ai_persistence::OfflineMutation,Failure>{
        use ai_persistence::OfflineMutation as M;
        let db=self.db.as_ref().ok_or(Failure::Invalid)?;
        Ok(match c{
            Command::PrepareChat=>M::CreateChat{chat:ConversationId::parse(&crate::db_review::generated_id("chat")?).map_err(|_|Failure::Invalid)?},
            Command::PrepareWorkspace=>M::CreateWorkspace{workspace:WorkspaceId::parse(&crate::db_review::generated_id("workspace")?).map_err(|_|Failure::Invalid)?},
            Command::PrepareProject=>M::CreateProject{workspace:db.workspace().clone(),project:ProjectId::parse(&crate::db_review::generated_id("project")?).map_err(|_|Failure::Invalid)?},
            Command::PrepareBinding=>M::BindProject{chat:db.chat().clone(),workspace:db.workspace().clone(),project:db.project().cloned().ok_or(Failure::Invalid)?},
            Command::PrepareDeleteChat=>M::DeleteChat{chat:db.chat().clone()},
            Command::PrepareRetire=>match self.catalog_candidate(Panel::Library).ok_or(Failure::Invalid)?{
                CatalogChoice::Workspace(workspace)=>M::RetireWorkspace{workspace},
                CatalogChoice::Project(project)=>M::RetireProject{workspace:db.workspace().clone(),project},
                _=>return Err(Failure::Invalid),
            },
            Command::PrepareClearTheme|Command::PrepareClearLanguage=>M::ClearPreference{scope:db.preference_scope(),
                key:if c==Command::PrepareClearTheme{ai_persistence::SettingKey::Theme}else{ai_persistence::SettingKey::Language}},
            Command::PrepareThemeLight|Command::PrepareThemeDark|Command::PrepareThemeSystem|Command::PrepareEnglish|Command::PrepareSpanish=>{
                use ai_persistence::{Setting,Theme,Language};
                let setting=match c{
                    Command::PrepareThemeLight=>Setting::Theme(Theme::Light),
                    Command::PrepareThemeDark=>Setting::Theme(Theme::Dark),
                    Command::PrepareThemeSystem=>Setting::Theme(Theme::System),
                    Command::PrepareEnglish=>Setting::Language(Language::English),
                    Command::PrepareSpanish=>Setting::Language(Language::Spanish),
                    _=>return Err(Failure::Invalid),
                };
                M::SetPreference{scope:db.preference_scope(),setting}
            }
            _=>return Err(Failure::Invalid),
        })
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn draft_control(&self,p:Panel,revision:u64,body:&str,confirming:bool)->Option<ControlSpec>{
        if p!=Panel::Chat||!self.db.as_ref().is_some_and(|db|db.write_lab()){return None;}
        let action=if !confirming&&!body.trim().is_empty()&&body.len()<=crate::MAX_DRAFT_BYTES{
            self.action(p,Command::PrepareMessage(revision))
        }else{None};
        Some(ControlSpec{id:"offline-prepare-message",label:Text::OfflinePrepareMessage,action,selected:false})
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn prepare_message(&mut self,p:Panel,revision:u64,draft_revision:u64,body:&str,confirming:bool)->(bool,Option<Notice>){
        let command=Command::PrepareMessage(draft_revision);
        if confirming||body.trim().is_empty()||body.len()>crate::MAX_DRAFT_BYTES||
            self.action(p,command)!=Some(Action::ServiceReview{panel:p,revision,command})||!self.advance(){return (false,None);}
        let Some(db)=self.db.as_ref()else{return (false,None);};
        let chat=db.chat().clone();
        let generated=crate::db_review::generated_id("message").and_then(|id|ai_domain::MessageId::parse(&id).map_err(|_|Failure::Invalid));
        match generated{
            Ok(message)=>{
                self.write_plan=Some((p,ai_persistence::OfflineMutation::AppendUserMessage{chat,message,body:body.to_owned()}));
                self.draft_revision=Some(draft_revision);(true,None)
            }
            Err(e)=>{self.result=Some((p,Err(e)));(true,Some(Notice::Failed))}
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn message_confirmation_matches(&self,revision:u64,body:&str,confirming:bool)->bool{
        match &self.write_plan{
            Some((_,ai_persistence::OfflineMutation::AppendUserMessage{chat,body:planned,..}))=>
                !confirming&&self.db.as_ref().is_some_and(|db|db.chat()==chat)&&self.draft_revision==Some(revision)&&planned==body,
            _=>true,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn take_saved_draft(&mut self)->Option<u64>{self.saved_draft_revision.take()}
    fn write_apply(&mut self,p:Panel,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            match c{
                Command::DiscardWrite=>{self.write_plan=None;self.draft_revision=None;None}
                Command::ConfirmWrite=>{
                    let (_,operation)=self.write_plan.take()?;
                    let path=self.db.as_ref()?.path().clone();
                    let work=operation.clone();let(tx,rx)=mpsc::sync_channel(1);
                    self.result=None;self.message=None;self.markdown=false;self.reuse_plan=None;self.catalog=None;self.catalog_back.clear();self.catalog_index=0;
                    self.write_receipt=None;self.saved_draft_revision=None;
                    if std::thread::Builder::new().name("rust-ai-offline-write".into()).spawn(move||{
                        let _=tx.send(crate::db_review::mutate(&path,work));
                    }).is_err(){
                        self.draft_revision=None;self.write_receipt=Some((operation,Err(Failure::Io)));return Some(Notice::Failed);
                    }
                    self.write_pending=Some((operation,rx));None
                }
                Command::PollWrite=>{
                    let (_,rx)=self.write_pending.as_ref()?;
                    let result=match rx.try_recv(){
                        Err(TryRecvError::Empty)=>return None,
                        Ok(result)=>result,
                        Err(TryRecvError::Disconnected)=>Err(Failure::Io),
                    };
                    let (operation,_)=self.write_pending.take()?;
                    let failed=result.is_err();
                    if !failed{
                        use ai_persistence::OfflineMutation as M;
                        if let Some(db)=self.db.as_mut(){
                            match &operation{
                                M::CreateChat{chat}=>{db.select_chat(chat.clone());self.history_pages.clear();}
                                M::CreateWorkspace{workspace}=>db.select_workspace(workspace.clone()),
                                M::CreateProject{project,..}=>db.select_project(project.clone()),
                                M::AppendUserMessage{chat,..}=>{
                                    if db.chat()==chat{self.history_pages.clear();}
                                    self.saved_draft_revision=self.draft_revision;
                                }
                                M::DeleteChat{chat}=>{
                                    if db.chat()==chat{self.history_pages.clear();}
                                }
                                M::RetireWorkspace{workspace}=>{
                                    if db.workspace()==workspace{db.clear_project();}
                                }
                                M::RetireProject{project,..}=>{
                                    if db.project()==Some(project){db.clear_project();}
                                }
                                M::BindProject{..}|M::SetPreference{..}|M::ClearPreference{..}=>{}
                            }
                        }
                    }
                    self.draft_revision=None;
                    let reload=!failed&&p==Panel::Chat&&matches!(&operation,ai_persistence::OfflineMutation::AppendUserMessage{..}|ai_persistence::OfflineMutation::CreateChat{..}|ai_persistence::OfflineMutation::BindProject{..});
                    self.write_receipt=Some((operation,result));
                    if reload{return self.read(p);}
                    failed.then_some(Notice::Failed)
                }
                _=>match self.build_write_plan(c){
                    Ok(op)=>{self.write_plan=Some((p,op));None}
                    Err(e)=>{self.result=Some((p,Err(e)));Some(Notice::Failed)}
                }
            }
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);None}
    }
    // Only compatible concrete preferences are applied. System/absent preferences
    // are intentionally not mapped to an arbitrary theme or language.
    fn appearance(&self,p:Panel)->Option<(Option<crate::Theme>,Option<Locale>)>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            use ai_persistence::{OfflineSnapshot,Setting,Theme,Language};
            if p!=Panel::Settings||self.appearance_consumed||self.pending.is_some(){return None;}
            let Some((Panel::Settings,Ok(Review::Database(OfflineSnapshot::Preferences{theme,language,..}))))=&self.result else{return None;};
            let theme=match theme.as_ref().map(|r|&r.value){
                Some(Setting::Theme(Theme::Dark))=>Some(crate::Theme::Dark),
                Some(Setting::Theme(Theme::Light))=>Some(crate::Theme::Light),_=>None,
            };
            let locale=match language.as_ref().map(|r|&r.value){
                Some(Setting::Language(Language::English))=>Some(Locale::En),
                Some(Setting::Language(Language::Spanish))=>Some(Locale::Es),_=>None,
            };
            (theme.is_some()||locale.is_some()).then_some((theme,locale))
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;None}
    }
    pub(crate) fn take_appearance(&mut self,p:Panel,revision:u64)->Option<(Option<crate::Theme>,Option<Locale>)>{
        if self.action(p,Command::ApplyAppearance)!=Some(Action::ServiceReview{panel:p,revision,command:Command::ApplyAppearance}){return None;}
        let appearance=self.appearance(p)?;
        if !self.advance(){return None;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.appearance_consumed=true;}
        Some(appearance)
    }
    pub(crate) fn invalidate_appearance(&mut self){
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if let Some(pending)=&self.pending{
                if pending.panel==Panel::Settings{pending.cancel.store(true,Ordering::Release);}
            }
            if self.appearance(Panel::Settings).is_some(){
                self.appearance_consumed=true;let _=self.advance();
            }
        }
    }
    fn enabled(&self,p:Panel,c:Command)->bool{
        if !self.visible(p)||self.revision==u64::MAX{return false;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.mapping_pending.is_some()||self.mapping_draft.is_some(){return self.mappings_enabled(p,c);}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.write_plan.is_some()||self.write_pending.is_some(){
            return self.write_enabled(p,c);
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.reuse_plan.is_some(){return self.reuse_enabled(p,c);}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if matches!(&self.result,Some((Panel::Library,Ok(Review::FileMappings(_))))){return self.mappings_enabled(p,c);}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if let Some((origin,Ok(Review::FileActivation{..})))=&self.result{return *origin==p&&(c==Command::Cancel||(c==Command::ActivateFiles&&self.files_enabled(p)));}
        match c{
            Command::ReadMappings|Command::ApplyMappings|Command::DiscardMappings|Command::MappingPrevious|Command::MappingNext|Command::RemoveMapping|Command::RestrictMapping|Command::SaveMappings|Command::EditMappings|Command::ReviewMappingDraft=>self.mappings_enabled(p,c),
            Command::PrepareMessage(_)|Command::PrepareChat|Command::PrepareWorkspace|Command::PrepareProject|Command::PrepareBinding|Command::ConfirmWrite|Command::DiscardWrite|Command::PollWrite|Command::PrepareDeleteChat|Command::PrepareRetire|Command::PrepareThemeLight|Command::PrepareThemeDark|Command::PrepareThemeSystem|Command::PrepareEnglish|Command::PrepareSpanish|Command::PrepareClearTheme|Command::PrepareClearLanguage=>self.write_enabled(p,c),
            Command::ConversationCatalog|Command::WorkspaceCatalog|Command::ProjectCatalog|Command::CatalogFirst|Command::CatalogPrevious|Command::CatalogNext|Command::CatalogPickPrevious|Command::CatalogPickNext|Command::CatalogOpen|Command::CatalogExit|Command::ClearProject=>self.catalog_enabled(p,c),
            Command::MessageMarkdown|Command::MessageSource|Command::MessageOpen|Command::MessageClose|Command::MessagePrevious|Command::MessageNext|Command::BodyPrevious|Command::BodyNext=>self.message_enabled(p,c),
            Command::PrepareReuse{..}|Command::ConfirmReuse(_)|Command::DiscardReuse=>self.reuse_enabled(p,c),
            Command::ActivateFiles=>self.files_enabled(p),
            Command::VerifyFiles=>self.verify_files_enabled(p),
            Command::RecheckActiveFiles|Command::PollActiveFiles=>false,
            Command::DeactivateFiles=>self.can_deactivate_files(p),
            Command::Read=>self.pending.is_none(),
            Command::Poll=>self.pending.is_some(),
            Command::ApplyAppearance=>self.appearance(p).is_some(),
            Command::HistoryPrevious=>self.history_target(p,false).is_some(),
            Command::HistoryNext=>self.history_target(p,true).is_some(),
            Command::Cancel=>self.pending.as_ref().is_some_and(|p|!p.cancel.load(Ordering::Acquire))||self.result.is_some(),
            Command::Apply=>p==Panel::Studio&&self.pending.is_none()&&matches!(&self.result,Some((Panel::Studio,Ok(Review::Manifest(m)))) if self.installed(&m.connector)!=Some(m)),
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
            ("service-review-read",if self.database_panel(p){Text::OfflineDbRead}else{Text::ServiceReviewRead},Command::Read,false),
            ("service-review-poll",Text::ServiceReviewPoll,Command::Poll,false),
            ("service-review-cancel",Text::ServiceReviewCancel,Command::Cancel,false),
        ];
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.database_panel(p)&&self.db.as_ref().is_some_and(|db|db.write_lab()){
            if p==Panel::Chat{
                controls.extend([
                    ("offline-prepare-chat",Text::OfflinePrepareChat,Command::PrepareChat,false),
                    ("offline-prepare-binding",Text::OfflinePrepareBinding,Command::PrepareBinding,false),
                    ("offline-prepare-delete-chat",Text::OfflinePrepareDeleteChat,Command::PrepareDeleteChat,false),
                ]);
            }
            if p==Panel::Library{
                controls.extend([
                    ("offline-prepare-workspace",Text::OfflinePrepareWorkspace,Command::PrepareWorkspace,false),
                    ("offline-prepare-project",Text::OfflinePrepareProject,Command::PrepareProject,false),
                    ("offline-prepare-retire",Text::OfflinePrepareRetire,Command::PrepareRetire,false),
                ]);
            }
            if p==Panel::Settings{
                controls.extend([
                    ("offline-preference-0",Text::OfflinePrepareThemeLight,Command::PrepareThemeLight,false),
                    ("offline-preference-1",Text::OfflinePrepareThemeDark,Command::PrepareThemeDark,false),
                    ("offline-preference-2",Text::OfflinePrepareThemeSystem,Command::PrepareThemeSystem,false),
                    ("offline-preference-3",Text::OfflinePrepareEnglish,Command::PrepareEnglish,false),
                    ("offline-preference-4",Text::OfflinePrepareSpanish,Command::PrepareSpanish,false),
                    ("offline-preference-5",Text::OfflinePrepareClearTheme,Command::PrepareClearTheme,false),
                    ("offline-preference-6",Text::OfflinePrepareClearLanguage,Command::PrepareClearLanguage,false),
                ]);
            }
            controls.extend([
                ("offline-write-confirm",Text::OfflineConfirmWrite,Command::ConfirmWrite,false),
                ("offline-write-discard",Text::OfflineDiscardWrite,Command::DiscardWrite,false),
                ("offline-write-poll",Text::OfflinePollWrite,Command::PollWrite,false),
            ]);
        }
        if p==Panel::Settings&&self.database_panel(p){
            controls.push(("offline-appearance-apply",Text::PreferencesCaptureApply,Command::ApplyAppearance,false));
        }
        if p==Panel::Chat&&self.database_panel(p){
            controls.extend([
                ("offline-history-previous",Text::Previous,Command::HistoryPrevious,false),
                ("offline-history-next",Text::Next,Command::HistoryNext,false),
                ("offline-message-open",Text::OfflineMessageOpen,Command::MessageOpen,false),
            ]);
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if p==Panel::Chat&&self.message.is_some(){
            controls.extend([
                ("offline-message-close",Text::OfflineMessageClose,Command::MessageClose,false),
                ("offline-message-prev",Text::OfflineMessagePrevious,Command::MessagePrevious,false),
                ("offline-message-next",Text::OfflineMessageNext,Command::MessageNext,false),
                ("offline-body-prev",Text::OfflineBodyPrevious,Command::BodyPrevious,false),
                ("offline-body-next",Text::OfflineBodyNext,Command::BodyNext,false),
                ("offline-markdown",Text::OfflineMarkdown,Command::MessageMarkdown,self.markdown),
                ("offline-source",Text::OfflineSource,Command::MessageSource,!self.markdown),
            ]);
        }
        if self.database_panel(p)&&matches!(p,Panel::Chat|Panel::Library){
            #[cfg(all(target_os="linux",feature="offline-db"))]
            if !self.file_bindings.is_empty(){
                controls.push(("offline-verify-files",Text::OfflineVerifyFiles,Command::VerifyFiles,false));
                controls.push(("offline-activate-files",if p==Panel::Chat{Text::OfflineActivateChatFiles}else{Text::OfflineActivateFiles},Command::ActivateFiles,false));
                controls.push(("offline-deactivate-files",Text::OfflineDeactivateFiles,Command::DeactivateFiles,false));
            }
            if p==Panel::Chat{
                controls.push(("offline-conversation-catalog",Text::OfflineConversationCatalog,Command::ConversationCatalog,false));
            }else{
                controls.extend([
                    ("offline-workspace-catalog",Text::OfflineWorkspaceCatalog,Command::WorkspaceCatalog,false),
                    ("offline-project-catalog",Text::OfflineProjectCatalog,Command::ProjectCatalog,false),
                    ("offline-project-clear",Text::OfflineClearProject,Command::ClearProject,false),
                ]);
            }
            #[cfg(all(target_os="linux",feature="offline-db"))]
            if self.catalog.is_some(){
                controls.extend([
                    ("offline-catalog-first",Text::OfflineCatalogFirst,Command::CatalogFirst,false),
                    ("offline-catalog-prev",Text::OfflineCatalogPrevious,Command::CatalogPrevious,false),
                    ("offline-catalog-next",Text::OfflineCatalogNext,Command::CatalogNext,false),
                    ("offline-catalog-pick-prev",Text::OfflinePickPrevious,Command::CatalogPickPrevious,false),
                    ("offline-catalog-pick-next",Text::OfflinePickNext,Command::CatalogPickNext,false),
                    ("offline-catalog-open",Text::OfflineCatalogOpen,Command::CatalogOpen,false),
                    ("offline-catalog-exit",Text::OfflineCatalogExit,Command::CatalogExit,false),
                ]);
            }
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if p==Panel::Library&&self.mapping_source.is_some(){
            controls.extend([
                ("offline-read-mappings",Text::OfflineReadMappings,Command::ReadMappings,false),
                ("offline-apply-mappings",Text::OfflineApplyMappings,Command::ApplyMappings,false),
                ("offline-discard-mappings",Text::OfflineDiscardMappings,Command::DiscardMappings,false),
            ]);
            if self.mapping_edit_lab{controls.extend([
                ("mapping-edit",Text::OfflineEditMappings,Command::EditMappings,false),
                ("mapping-review-draft",Text::OfflineReviewMappingDraft,Command::ReviewMappingDraft,false),
            ]);}
            if self.mapping_write_lab{
                controls.extend([
                    ("mapping-prev",Text::Previous,Command::MappingPrevious,false),
                    ("mapping-next",Text::Next,Command::MappingNext,false),
                    ("mapping-remove",Text::OfflineRemoveMapping,Command::RemoveMapping,false),
                    ("mapping-restrict",Text::OfflineRestrictMapping,Command::RestrictMapping,false),
                    ("mapping-save",Text::OfflineSaveMappings,Command::SaveMappings,false),
                ]);
                if !controls.iter().any(|c|c.2==Command::PollWrite){controls.push(("mapping-poll",Text::OfflinePollWrite,Command::PollWrite,false));}
            }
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
        let path=self.path(p)?.clone();self.result=None;
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.message=None;self.markdown=false;self.reuse_plan=None;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.catalog.is_some(){self.catalog_index=0;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if p==Panel::Settings{self.appearance_consumed=false;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        let db_request=self.catalog.clone().or_else(||self.db.as_ref().and_then(|c|c.request(p))).map(|request|match request{
            ai_persistence::OfflineRequest::Chat{chat,after}=>ai_persistence::OfflineRequest::Chat{chat,after:self.history_pages.last().copied().unwrap_or(after)},
            other=>other,
        });
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-service-review".into()).spawn(move||{
            let result=(||{
                #[cfg(all(target_os="linux",feature="offline-db"))]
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
    fn poll(&mut self,p:Panel)->Option<Notice>{
        let pending=self.pending.as_ref()?;
        let result=match pending.rx.try_recv(){Err(TryRecvError::Empty)=>return None,Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        let origin=pending.panel;
        let discard=pending.cancel.load(Ordering::Acquire)||p!=origin;
        self.pending=None;if discard{
            #[cfg(all(target_os="linux",feature="offline-db"))]
            {self.mapping_before=None;}
            return None;
        }
        let failed=result.is_err();
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if failed{self.mapping_before=None;}
        self.result=Some((origin,result));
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
        // Appearance is handed to Model via take_appearance, not this metadata dispatcher.
        if matches!(c,Command::ApplyAppearance|Command::PrepareMessage(_)|Command::PrepareReuse{..}|Command::ConfirmReuse(_)|Command::ActivateFiles|Command::DeactivateFiles)||self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c})||!self.advance(){return (false,None);}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if c==Command::PollWrite&&self.mapping_pending.is_some(){return (true,self.mapping_apply(p,c));}
        let notice=match c{
            Command::ReadMappings|Command::ApplyMappings|Command::DiscardMappings|Command::MappingPrevious|Command::MappingNext|Command::RemoveMapping|Command::RestrictMapping|Command::SaveMappings|Command::EditMappings|Command::ReviewMappingDraft=>self.mapping_apply(p,c),
            Command::PrepareMessage(_)|Command::PrepareChat|Command::PrepareWorkspace|Command::PrepareProject|Command::PrepareBinding|Command::ConfirmWrite|Command::DiscardWrite|Command::PollWrite|Command::PrepareDeleteChat|Command::PrepareRetire|Command::PrepareThemeLight|Command::PrepareThemeDark|Command::PrepareThemeSystem|Command::PrepareEnglish|Command::PrepareSpanish|Command::PrepareClearTheme|Command::PrepareClearLanguage=>self.write_apply(p,c),
            Command::ConversationCatalog|Command::WorkspaceCatalog|Command::ProjectCatalog|Command::CatalogFirst|Command::CatalogPrevious|Command::CatalogNext|Command::CatalogPickPrevious|Command::CatalogPickNext|Command::CatalogOpen|Command::CatalogExit|Command::ClearProject=>self.catalog_apply(p,c),
            Command::MessageMarkdown|Command::MessageSource|Command::MessageOpen|Command::MessageClose|Command::MessagePrevious|Command::MessageNext|Command::BodyPrevious|Command::BodyNext=>self.message_apply(p,c),
            Command::PrepareReuse{..}|Command::ConfirmReuse(_)=>None,
            Command::DiscardReuse=>{
                #[cfg(all(target_os="linux",feature="offline-db"))]
                {self.reuse_plan=None;}
                None
            }
            Command::VerifyFiles=>self.verify_files(p),
            Command::RecheckActiveFiles|Command::PollActiveFiles=>None,
            Command::ApplyAppearance|Command::ActivateFiles|Command::DeactivateFiles=>None,
            Command::Read=>self.read(p),
            Command::HistoryPrevious=>self.move_history(p,false),
            Command::HistoryNext=>self.move_history(p,true),Command::Poll=>self.poll(p),
            Command::Cancel=>{if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}self.result=None;
                #[cfg(all(target_os="linux",feature="offline-db"))]
                {self.message=None;self.markdown=false;self.reuse_plan=None;}
                None},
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
        let mut rows=vec![if self.database_panel(p){
            tr(l,"Offline SQLite · direct local owner read","SQLite offline · lectura directa del propietario local")
        }else if p==Panel::Studio{
            tr(l,"Connector metadata laboratory · no packages, accounts or tools installed","Laboratorio de metadatos de conectores · sin paquetes, cuentas ni herramientas instalados")
        }else if p==Panel::Context{tr(l,"Context ledger review · declared metadata only","Revisión del ledger de contexto · solo metadatos declarados")}
        else if p==Panel::Agents{tr(l,"Delegation plan review · no runtime queue","Revisión del plan de delegación · sin cola de ejecución")}
        else{tr(l,"Provider contract review · declared input, not authenticated","Revisión de contrato de proveedor · entrada declarada, sin autenticar")}.into()];
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if matches!(p,Panel::Chat|Panel::Library)&&!self.file_bindings.is_empty(){
            rows.push(format!("{}: {}",tr(l,"Explicit file mappings","Asociaciones explícitas de archivos"),self.file_bindings.len()));
            if let Some(binding)=self.file_binding(p){
                rows.push(format!("{}: {} · {}",if binding.write_lab{tr(l,"Open mapped files (explicit write laboratory)","Abrir archivos asociados (laboratorio de escritura explícita)")}else{tr(l,"Open mapped files (read-only)","Abrir archivos asociados (solo lectura)")},binding.label(),crate::git_capture::escaped(binding.root.to_string_lossy().as_bytes(),256)));
            }
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if p==Panel::Library{
            if self.mapping_pending.is_some(){rows.push(tr(l,"Confirmed mapping write in progress; poll for result.","Escritura de asociaciones confirmada en curso; consulta el resultado.").into());}
            if let Some(ok)=self.mapping_receipt{rows.push(if ok{tr(l,"Mapping restrictions saved and observed.","Restricciones guardadas y observadas.")}else{tr(l,"Mapping save not confirmed; reload before activating. No automatic retry.","Guardado sin confirmar; recarga antes de activar. Sin reintento automático.")}.into());}
        }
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
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if p==Panel::Chat&&self.database_panel(p){
            rows.push(tr(l,"Offline history: Previous/Next reads a new page of up to four messages. A full page may lead to an empty page; this is not a stable database snapshot.",
                "Historial offline: Anterior/Siguiente consulta otra página de hasta cuatro mensajes. Una página completa puede conducir a una vacía; no es una captura estable de la base de datos.").into());
            if let Some(cursor)=self.history_pages.last(){rows.push(format!("{}: {cursor}",tr(l,"Requested history cursor","Cursor de historial solicitado")));}
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.database_panel(p)&&self.catalog.is_some(){
            let count=self.catalog_len(p);
            rows.push(format!("{}: {}",tr(l,"Catalog selection","Selección de catálogo"),
                if count==0{"—".into()}else{format!("{}/{}",self.catalog_index+1,count)}));
            rows.push(tr(l,"Select a numbered record and confirm. Retired entries cannot be selected. A full page may lead to an empty next page.",
                "Selecciona un registro numerado y confirma. Los retirados no se pueden seleccionar. Una página completa puede conducir a una siguiente vacía.").into());
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if matches!(p,Panel::Library|Panel::Settings){
            if let Some(db)=&self.db{
                rows.push(format!("{}: {} · {}: {}",tr(l,"Selected workspace","Espacio seleccionado"),db.workspace().as_str(),
                    tr(l,"Preference project","Proyecto de preferencias"),db.project().map(|id|id.as_str()).unwrap_or("—")));
            }
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.database_panel(p)&&self.db.as_ref().is_some_and(|db|db.write_lab()){
            rows.push(tr(l,"Offline write lab · explicit confirmation · daemon stopped","Laboratorio de escritura offline · confirmación explícita · daemon detenido").into());
            if let Some((origin,op))=&self.write_plan{
                if *origin==p{rows.push(format!("{}: {}",tr(l,"Confirm exact operation","Confirma la operación exacta"),crate::db_review::mutation_label(op,l)));}
            }
            if let Some((op,_))=&self.write_pending{
                rows.push(format!("{}: {}",tr(l,"Write in progress; poll, do not retry","Escritura en curso; consulta, no repitas"),crate::db_review::mutation_label(op,l)));
            }
            if let Some((op,result))=&self.write_receipt{
                rows.push(format!("{}: {}",if result.is_ok(){tr(l,"Committed; read again","Confirmada; vuelve a consultar")}
                    else{tr(l,"Not confirmed; read before any retry","Sin confirmar; consulta antes de repetir")},crate::db_review::mutation_label(op,l)));
                if let Err(e)=result{rows.push(catalog_capture::failure_text(l,*e).into());}
            }
        }
        if let Some(pending)=&self.pending{
            rows.push(if pending.cancel.load(Ordering::Acquire){tr(l,"Cancelled read draining; poll before retry.","Lectura cancelada en curso; consulta antes de repetir.")}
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
            #[cfg(all(target_os="linux",feature="offline-db"))]
            Ok(Review::FileActivation{binding,observed})=>{
                rows.push(format!("{}: {} · {}",tr(l,"Verified mapping","Asociación comprobada"),binding.label(),if binding.write_lab{"write-lab"}else{"read"}));
                rows.push(format!("{}: {}",tr(l,"Root","Raíz"),crate::git_capture::escaped(binding.root.as_os_str().as_encoded_bytes(),4096)));
                rows.push(format!("{}: {}",tr(l,"Control directory","Directorio de control"),crate::git_capture::escaped(binding.control.as_os_str().as_encoded_bytes(),4096)));
                rows.push(if observed.elapsed()<std::time::Duration::from_secs(30){tr(l,"Confirm within 30 seconds of verification start; no continuous lease.","Confirma antes de 30 segundos desde el inicio de comprobación; sin lease continuo.")}else{tr(l,"Verification expired; cancel and reread the catalog.","Comprobación caducada; cancela y vuelve a leer el catálogo.")}.into());
            }
            #[cfg(all(target_os="linux",feature="offline-db"))]
            Ok(Review::FileMappings(bindings))=>{
                rows.push(format!("{}: {}",tr(l,"Reviewed replacement mappings","Asociaciones de reemplazo revisadas"),bindings.len()));
                for (i,b) in bindings.iter().enumerate(){
                    rows.push(format!("{}{} · {}",if self.mapping_write_lab&&i==self.mapping_index{"▶ "}else{""},b.label(),if b.write_lab{"write-lab"}else{"read"}));
                    rows.push(format!("{}: {}",tr(l,"Root","Raíz"),crate::git_capture::escaped(b.root.as_os_str().as_encoded_bytes(),4096)));
                    rows.push(format!("{}: {}",tr(l,"Control directory","Directorio de control"),crate::git_capture::escaped(b.control.as_os_str().as_encoded_bytes(),4096)));
                }
                if self.mapping_draft.is_some(){rows.push(tr(l,"Paste the complete replacement TSV: header rust-ai-project-files-v1, then mode, workspace, project or -, root, control, separated by tabs; final newline required.","Pega el TSV completo: cabecera rust-ai-project-files-v1 y filas modo, workspace, proyecto o -, raíz, control, separados por tabuladores; salto final obligatorio.").into());}
                else if self.mapping_before.is_some(){rows.push(if self.mapping_edit_lab{tr(l,"Save confirms the entire replacement, including any new paths and write-lab grants. No automatic activation.","Guardar confirma el reemplazo íntegro, incluidas rutas nuevas y permisos write-lab. Sin activación automática.")}else{tr(l,"Save confirms these restrictions on disk. Discard keeps the original manifest.","Guardar confirma estas restricciones en disco. Descartar conserva el manifiesto original.")}.into());}
                else{rows.push(tr(l,"Confirm replaces this window's mappings only. It does not open files or write the manifest.","Confirmar reemplaza solo las asociaciones de esta ventana. No abre archivos ni escribe el manifiesto.").into());}
            }
            #[cfg(all(target_os="linux",feature="offline-db"))]
            Ok(Review::Database(r))=>{
                if let Some((i,start))=self.message.filter(|_|p==Panel::Chat){
                    if let Some(message)=self.history_messages(p).and_then(|m|m.get(i)){
                        if self.markdown{
                            rows.push(format!("#{} · {} · {} · {}",message.sequence,message.id.as_str(),message.role.as_str(),tr(l,"Inert Markdown view","Vista Markdown inerte")));
                        }else{rows.extend(crate::db_review::body_lines(message,start,l));}
                        if let Some((_,quote,text))=&self.reuse_plan{
                            rows.push(format!("{} · #{} · {} {}",if *quote{tr(l,"Append quote to draft","Añadir cita al borrador")}else{tr(l,"Replace draft with user message","Reemplazar borrador por mensaje de usuario")},message.sequence,text.len(),tr(l,"bytes","bytes")));
                        }
                    }
                }else{rows.extend(crate::db_review::lines(r,l));}
                if p==Panel::Settings{
                    rows.push(if self.appearance_consumed{tr(l,"Appearance review consumed or invalidated; read again before applying.","Revisión de apariencia consumida o invalidada; vuelve a consultar antes de aplicar.")}
                        else{tr(l,"Compatible concrete preferences may be applied to this window only. System and unset values are left unchanged.","Las preferencias concretas compatibles pueden aplicarse solo a esta ventana. Los valores del sistema o sin establecer no se modifican.")}.into());
                }
            },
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
        for p in [Panel::Chat,Panel::Library,Panel::Settings]{
            assert!(v.visible(p));assert_eq!(v.controls(p).len(),if p==Panel::Chat{7}else if p==Panel::Settings{4}else{6});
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
    #[test]fn database_history_cursor_is_scoped_bounded_and_revision_guarded()->io::Result<()>{
        use ai_persistence::{HistoryMessage,MessageRole,OfflineSnapshot};
        use ai_domain::MessageId;
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"7".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let chat=ConversationId::parse("c").map_err(|_|invalid())?;
        let id=MessageId::parse("m").map_err(|_|invalid())?;
        let messages=(8..=11).map(|sequence|HistoryMessage{sequence,id:id.clone(),role:MessageRole::User,body:"test".into(),created_ms:0}).collect();
        v.result=Some((Panel::Chat,Ok(Review::Database(OfflineSnapshot::Chat{chat:chat.clone(),after:7,conversations:vec![],messages,project:None}))));
        assert_eq!(v.history_target(Panel::Chat,true),Some(11));
        assert_eq!(v.history_target(Panel::Library,true),None);
        assert!(v.action(Panel::Chat,Command::HistoryPrevious).is_none());
        let revision=v.revision;
        assert!(v.advance());
        assert!(!v.apply(Panel::Chat,revision,Command::HistoryNext).0);
        v.history_pages=vec![7,11];
        assert_eq!(v.history_target(Panel::Chat,false),Some(7));
        assert_eq!(v.history_target(Panel::Chat,true),None); // old result cannot authorize a new page
        v.result=Some((Panel::Chat,Ok(Review::Database(OfflineSnapshot::Chat{chat,after:11,conversations:vec![],messages:vec![],project:None}))));
        assert!(v.action(Panel::Chat,Command::HistoryNext).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryPrevious).is_some());
        v.navigate(Panel::Chat,Panel::Library);
        assert!(v.history_pages.is_empty());assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn database_appearance_is_explicit_single_use_and_manual_changes_invalidate()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,PreferenceScope,ResolvedPreference,Setting,Theme,Language};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let sample=|theme:Theme,language:Option<Language>|Some((Panel::Settings,Ok(Review::Database(OfflineSnapshot::Preferences{
            scope:PreferenceScope::Global,theme:Some(ResolvedPreference{value:Setting::Theme(theme),source:PreferenceScope::Global}),
            language:language.map(|value|ResolvedPreference{value:Setting::Language(value),source:PreferenceScope::Global}),
        }))));
        v.result=sample(Theme::System,Some(Language::Spanish));
        let rev=v.revision;
        assert!(v.take_appearance(Panel::Chat,rev).is_none());
        assert_eq!(v.take_appearance(Panel::Settings,rev),Some((None,Some(Locale::Es))));
        assert!(v.take_appearance(Panel::Settings,v.revision).is_none());
        v.appearance_consumed=false;v.result=sample(Theme::Dark,None);
        assert!(v.appearance(Panel::Settings).is_some());
        v.invalidate_appearance();
        assert!(v.take_appearance(Panel::Settings,v.revision).is_none());
        v.appearance_consumed=false;v.result=sample(Theme::System,None);
        assert!(v.action(Panel::Settings,Command::ApplyAppearance).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn catalog_only_selects_current_page_and_rejects_retired_or_stale_scope()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,OfflineRequest as R,WorkspaceRecord,ProjectRecord};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let w=WorkspaceId::parse("w").map_err(|_|invalid())?;
        let other=WorkspaceId::parse("other").map_err(|_|invalid())?;
        let project=ProjectId::parse("p").map_err(|_|invalid())?;
        v.catalog=Some(R::WorkspaceCatalog{after:None});
        v.result=Some((Panel::Library,Ok(Review::Database(S::WorkspaceCatalog{after:None,records:vec![
            WorkspaceRecord{id:w.clone(),retired:true},WorkspaceRecord{id:other.clone(),retired:false}
        ]}))));
        assert!(v.action(Panel::Library,Command::CatalogOpen).is_none());
        let revision=v.revision;
        assert!(v.apply(Panel::Library,revision,Command::CatalogPickNext).0);
        assert!(matches!(v.catalog_candidate(Panel::Library),Some(CatalogChoice::Workspace(id)) if id==other));
        assert!(!v.apply(Panel::Library,revision,Command::CatalogOpen).0);
        assert!(v.action(Panel::Chat,Command::CatalogOpen).is_none());
        v.catalog=Some(R::ProjectCatalog{workspace:other.clone(),after:None});v.catalog_index=0;
        v.result=Some((Panel::Library,Ok(Review::Database(S::ProjectCatalog{workspace:other.clone(),after:None,records:vec![
            ProjectRecord{id:project,workspace:other,retired:false}
        ]}))));
        assert!(v.catalog_candidate(Panel::Library).is_none());
        v.navigate(Panel::Library,Panel::Settings);assert!(v.catalog.is_none());assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn full_message_controls_are_revision_bound_and_clear_on_navigation()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,HistoryMessage,MessageRole};
        use ai_domain::MessageId;
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let chat=ConversationId::parse("c").map_err(|_|invalid())?;
        let id=MessageId::parse("m").map_err(|_|invalid())?;
        let messages=(1..=2).map(|sequence|HistoryMessage{sequence,id:id.clone(),role:MessageRole::User,body:"é".repeat(300),created_ms:0}).collect();
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat,after:0,conversations:vec![],messages,project:None}))));
        let rev=v.revision;assert!(v.apply(Panel::Chat,rev,Command::MessageOpen).0);
        assert!(!v.apply(Panel::Chat,rev,Command::BodyNext).0);
        assert!(v.apply(Panel::Chat,v.revision,Command::BodyNext).0);
        assert!(v.message.is_some_and(|(_,offset)|offset>0));
        assert!(v.apply(Panel::Chat,v.revision,Command::BodyPrevious).0);
        assert_eq!(v.message,Some((0,0)));
        assert!(v.apply(Panel::Chat,v.revision,Command::MessageNext).0);
        assert_eq!(v.message,Some((1,0)));
        v.navigate(Panel::Chat,Panel::Library);
        assert!(v.message.is_none());assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn offline_write_controls_require_opt_in_confirmation_and_current_revision()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let mut args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args.clone())?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        assert!(v.action(Panel::Chat,Command::PrepareChat).is_none());
        args[1]="--offline-db-write-lab".into();
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        v.configure_db(config);let rev=v.revision;
        assert!(v.action(Panel::Chat,Command::ConfirmWrite).is_none());
        assert!(v.apply(Panel::Chat,rev,Command::PrepareChat).0);
        assert!(v.write_plan.is_some());assert!(v.write_pending.is_none());
        assert!(!v.apply(Panel::Chat,rev,Command::ConfirmWrite).0);
        assert!(v.action(Panel::Chat,Command::Read).is_none());
        assert!(v.action(Panel::Library,Command::ConfirmWrite).is_none());
        v.navigate(Panel::Chat,Panel::Library);assert!(v.write_plan.is_none());
        assert!(v.action(Panel::Library,Command::ConfirmWrite).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn destructive_and_preference_plans_require_observed_targets()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,OfflineMutation as M,OfflineRequest as R,WorkspaceRecord,PreferenceScope,Setting,Theme};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db-write-lab".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        assert!(v.action(Panel::Chat,Command::PrepareDeleteChat).is_none());
        assert!(v.action(Panel::Library,Command::PrepareRetire).is_none());
        assert!(v.action(Panel::Settings,Command::PrepareThemeDark).is_none());
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let w=WorkspaceId::parse("w").map_err(|_|invalid())?;
        let chat=ConversationId::parse("c").map_err(|_|invalid())?;
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat:chat.clone(),after:0,conversations:vec![],messages:vec![],project:None}))));
        assert!(v.apply(Panel::Chat,v.revision,Command::PrepareDeleteChat).0);
        assert!(matches!(&v.write_plan,Some((Panel::Chat,M::DeleteChat{chat:id})) if id==&chat));
        assert!(v.apply(Panel::Chat,v.revision,Command::DiscardWrite).0);
        v.catalog=Some(R::WorkspaceCatalog{after:None});
        v.result=Some((Panel::Library,Ok(Review::Database(S::WorkspaceCatalog{after:None,records:vec![WorkspaceRecord{id:w.clone(),retired:true}]}))));
        assert!(v.action(Panel::Library,Command::PrepareRetire).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(S::WorkspaceCatalog{after:None,records:vec![WorkspaceRecord{id:w.clone(),retired:false}]}))));
        assert!(v.apply(Panel::Library,v.revision,Command::PrepareRetire).0);
        assert!(matches!(&v.write_plan,Some((Panel::Library,M::RetireWorkspace{workspace})) if workspace==&w));
        v.navigate(Panel::Library,Panel::Settings);
        let scope=PreferenceScope::Workspace(w);
        v.result=Some((Panel::Settings,Ok(Review::Database(S::Preferences{scope:scope.clone(),theme:None,language:None}))));
        assert!(v.apply(Panel::Settings,v.revision,Command::PrepareThemeDark).0);
        assert!(matches!(&v.write_plan,Some((Panel::Settings,M::SetPreference{scope:s,setting:Setting::Theme(Theme::Dark)})) if s==&scope));
        assert!(v.apply(Panel::Settings,v.revision,Command::DiscardWrite).0);
        assert!(v.apply(Panel::Settings,v.revision,Command::PrepareClearTheme).0);
        assert!(matches!(&v.write_plan,Some((Panel::Settings,M::ClearPreference{scope:s,..})) if s==&scope));
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn offline_composer_is_bound_to_verified_chat_not_fixture()->io::Result<()>{
        use ai_persistence::OfflineSnapshot as S;
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db-write-lab".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let id=|s|ConversationId::parse(s).map_err(|_|io::Error::other("test id"));
        assert!(v.offline_chat_configured());assert!(v.offline_composer_generation(Panel::Chat).is_none());
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat:id("other")?,after:0,conversations:vec![],messages:vec![],project:None}))));
        assert!(v.offline_composer_generation(Panel::Chat).is_none());
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat:id("c")?,after:0,conversations:vec![],messages:vec![],project:None}))));
        let rev=v.offline_composer_generation(Panel::Chat).ok_or_else(||io::Error::other("composer"))?;
        assert!(v.prepare_message(Panel::Chat,rev,7,"hello",false).0);
        assert!(v.offline_composer_generation(Panel::Chat).is_some_and(|n|n>rev));
        assert!(v.message_confirmation_matches(7,"hello",false));
        v.db.as_mut().ok_or_else(||io::Error::other("db"))?.select_chat(id("other")?);
        assert!(!v.message_confirmation_matches(7,"hello",false));assert!(v.offline_composer_generation(Panel::Chat).is_none());
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn local_message_plan_binds_draft_revision_and_exact_body()->io::Result<()>{
        use ai_persistence::OfflineSnapshot as S;
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db-write-lab".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let chat=ConversationId::parse("c").map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"test id"))?;
        assert!(v.draft_control(Panel::Chat,7,"hello",false).is_some_and(|c|c.action.is_none()));
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat,after:0,conversations:vec![],messages:vec![],project:None}))));
        assert!(!v.apply(Panel::Chat,v.revision,Command::PrepareMessage(7)).0);
        let rev=v.revision;
        assert!(v.prepare_message(Panel::Chat,rev,7,"hello",false).0);
        assert!(v.message_confirmation_matches(7,"hello",false));
        assert!(!v.message_confirmation_matches(8,"hello",false));
        assert!(!v.message_confirmation_matches(7,"different",false));
        assert!(!v.message_confirmation_matches(7,"hello",true));
        assert!(v.apply(Panel::Chat,v.revision,Command::DiscardWrite).0);
        assert!(v.write_plan.is_none());assert!(v.draft_revision.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn real_message_render_and_reuse_use_current_revision()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,HistoryMessage,MessageRole};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        let invalid=||io::Error::new(io::ErrorKind::InvalidData,"test id");
        let chat=ConversationId::parse("c").map_err(|_|invalid())?;
        let id=ai_domain::MessageId::parse("m").map_err(|_|invalid())?;
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat,after:0,conversations:vec![],messages:vec![HistoryMessage{sequence:1,id,role:MessageRole::User,body:"# hello".into(),created_ms:0}],project:None}))));
        assert!(v.apply(Panel::Chat,v.revision,Command::MessageOpen).0);
        assert!(v.apply(Panel::Chat,v.revision,Command::MessageMarkdown).0);
        assert!(!v.markdown_blocks(Panel::Chat).is_empty());
        assert!(v.action(Panel::Chat,Command::BodyNext).is_none());
        let candidate=v.reuse_candidate(Panel::Chat,false,false).ok_or_else(invalid)?;
        let rev=v.revision;
        assert!(v.prepare_reuse(Panel::Chat,rev,4,false,candidate,false));
        assert!(v.take_reuse(Panel::Chat,rev,4).is_none());
        assert!(v.take_reuse(Panel::Chat,v.revision,5).is_none());
        assert_eq!(v.take_reuse(Panel::Chat,v.revision,4),Some((false,"# hello".into())));
        v.navigate(Panel::Chat,Panel::Library);
        assert!(v.markdown_blocks(Panel::Chat).is_empty());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn file_activation_requires_current_active_catalog_record_and_exact_binding()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,OfflineRequest as R,WorkspaceRecord};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"test id"))?;
        let mut v=View::default();v.configure_db(config);
        v.configure_files(vec![crate::db_review::FileBinding{workspace:w.clone(),project:None,root:dir.path().join("source"),control:dir.path().join("control"),write_lab:false}]);
        assert!(v.action(Panel::Library,Command::ActivateFiles).is_none());
        v.catalog=Some(R::WorkspaceCatalog{after:None});
        v.result=Some((Panel::Library,Ok(Review::Database(S::WorkspaceCatalog{after:None,records:vec![WorkspaceRecord{id:w.clone(),retired:true}]}))));
        assert!(v.action(Panel::Library,Command::ActivateFiles).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(S::WorkspaceCatalog{after:None,records:vec![WorkspaceRecord{id:w.clone(),retired:false}]}))));
        let rev=v.revision;assert!(v.activate_files(Panel::Library,rev+1).is_none());assert!(v.activate_files(Panel::Library,rev).is_none());
        let binding=v.file_binding(Panel::Library).ok_or_else(||io::Error::other("candidate"))?.clone();
        v.result=Some((Panel::Library,Ok(Review::FileActivation{binding,observed:std::time::Instant::now()})));
        assert!(v.activate_files(Panel::Library,rev).is_some_and(|b|b.workspace==w));
        assert!(v.activate_files(Panel::Library,rev).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn chat_mapping_uses_persisted_project_not_library_selection()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot as S,ProjectRef};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"other".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let invalid=||io::Error::other("test id");
        let w=WorkspaceId::parse("w").map_err(|_|invalid())?;
        let project=ProjectId::parse("p").map_err(|_|invalid())?;
        let chat=ConversationId::parse("c").map_err(|_|invalid())?;
        let mut v=View::default();v.configure_db(config);
        let b=crate::db_review::FileBinding{workspace:w.clone(),project:Some(project.clone()),root:dir.path().join("source"),control:dir.path().join("control"),write_lab:false};
        v.configure_files(vec![b.clone()]);
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat:chat.clone(),after:0,conversations:vec![],messages:vec![],project:None}))));
        assert!(v.file_binding(Panel::Chat).is_none());
        v.result=Some((Panel::Chat,Ok(Review::Database(S::Chat{chat,after:0,conversations:vec![],messages:vec![],project:Some(ProjectRef{workspace:w,project})}))));
        assert!(v.file_binding(Panel::Chat)==Some(&b));
        let rev=v.revision;assert!(v.activate_files(Panel::Chat,rev+1).is_none());assert!(v.activate_files(Panel::Chat,rev).is_none());
        v.result=Some((Panel::Chat,Ok(Review::FileActivation{binding:b.clone(),observed:std::time::Instant::now()})));
        assert!(v.activate_files(Panel::Chat,rev)==Some(b));
        assert!(v.deactivate_files(Panel::Chat,v.revision));assert!(!v.deactivate_files(Panel::Chat,rev));
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn active_mapping_expiry_and_sticky_revocation()->io::Result<()>{
        use std::time::{Instant,Duration};
        let binding=crate::db_review::FileBinding{workspace:WorkspaceId::parse("w").map_err(|_|io::Error::other("scope"))?,project:None,root:"/root".into(),control:"/control".into(),write_lab:true};
        let mut v=View::default();v.active_files=Some(ActiveFiles{binding,chat:None,observed:Instant::now(),pending:None,failed:None,revoked:false,last_attempt:Instant::now(),effect_blocked:Arc::new(AtomicBool::new(false)),effect_revoked:Arc::new(AtomicBool::new(false))});
        assert!(v.mapped_current());assert!(!v.active_files.as_ref().is_some_and(ActiveFiles::due));
        let (empty_tx,empty_rx)=mpsc::sync_channel(1);v.active_files.as_mut().ok_or_else(||io::Error::other("active"))?.pending=Some(empty_rx);
        let before=v.revision;assert!(!v.apply_active_check(Panel::Explorer,before,Command::PollActiveFiles).0);assert_eq!(before,v.revision);
        assert!(!v.active_scope_requires_stop());drop(empty_tx);v.active_files.as_mut().ok_or_else(||io::Error::other("active"))?.pending=None;
        let a=v.active_files.as_mut().ok_or_else(||io::Error::other("active"))?;a.observed=Instant::now().checked_sub(Duration::from_secs(121)).ok_or_else(||io::Error::other("clock"))?;
        assert!(!v.mapped_current());assert!(v.active_scope_requires_stop());assert!(v.active_files.as_ref().is_some_and(ActiveFiles::due));assert!(v.active_check_action(Panel::Explorer,Command::RecheckActiveFiles).is_some());
        let(tx,rx)=mpsc::sync_channel(1);tx.send(Err(Failure::Changed)).map_err(|_|io::Error::other("channel"))?;
        v.active_files.as_mut().ok_or_else(||io::Error::other("active"))?.pending=Some(rx);
        let rev=v.revision;assert!(v.apply_active_check(Panel::Changes,rev,Command::PollActiveFiles).0);
        assert!(v.mapped_revoked());assert!(!v.mapped_current());assert!(v.active_check_action(Panel::Explorer,Command::RecheckActiveFiles).is_none());
        assert!(!v.apply_active_check(Panel::Changes,rev,Command::PollActiveFiles).0);v.forget_active_files();assert!(!v.mapped_revoked());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn reviewed_mapping_replacement_is_single_use_and_can_revoke_all()->io::Result<()>{
        let dir=tempfile::tempdir()?;let base=dir.path().to_path_buf();
        let args=vec!["fixtures".into(),"--offline-db".into(),base.clone().into_os_string(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);
        v.configure_mapping_source(crate::db_review::MappingSource{path:base.join("map.tsv"),instance:base.clone(),fixtures:base.join("fixtures"),session:None});
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("test id"))?;
        v.configure_files(vec![crate::db_review::FileBinding{workspace:w,project:None,root:base.join("source"),control:base.join("control"),write_lab:false}]);
        assert!(v.action(Panel::Library,Command::ApplyMappings).is_none());
        v.result=Some((Panel::Library,Ok(Review::FileMappings(vec![]))));let rev=v.revision;
        assert!(!v.apply(Panel::Library,rev+1,Command::ApplyMappings).0);assert_eq!(v.file_bindings.len(),1);
        assert!(v.apply(Panel::Library,rev,Command::ApplyMappings).0);assert!(v.file_bindings.is_empty());
        assert!(!v.apply(Panel::Library,rev,Command::ApplyMappings).0);Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn mapping_restriction_requires_opt_in_and_explicit_save()->io::Result<()>{
        let dir=tempfile::tempdir()?;let base=dir.path().to_path_buf();
        let args=vec!["fixtures".into(),"--offline-db".into(),base.clone().into_os_string(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);v.configure_mapping_source(crate::db_review::MappingSource{path:base.join("map.tsv"),instance:base.clone(),fixtures:base.join("fixtures"),session:None});
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("test id"))?;
        let b=crate::db_review::FileBinding{workspace:w,project:None,root:base.join("source"),control:base.join("control"),write_lab:true};
        v.configure_files(vec![b.clone()]);v.result=Some((Panel::Library,Ok(Review::FileMappings(vec![b]))));
        assert!(v.action(Panel::Library,Command::RestrictMapping).is_none());v.enable_mapping_write_lab();
        let rev=v.revision;assert!(v.apply(Panel::Library,rev,Command::RestrictMapping).0);
        assert!(v.action(Panel::Library,Command::ApplyMappings).is_none());assert!(v.action(Panel::Library,Command::SaveMappings).is_some());assert!(v.file_bindings[0].write_lab);
        assert!(!v.apply(Panel::Library,rev,Command::SaveMappings).0);assert!(v.apply(Panel::Library,v.revision,Command::DiscardMappings).0);assert!(v.file_bindings[0].write_lab);Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn full_mapping_input_requires_independent_opt_in_and_review()->io::Result<()>{
        let dir=tempfile::tempdir()?;let base=dir.path().to_path_buf();
        let args=vec!["fixtures".into(),"--offline-db".into(),base.clone().into_os_string(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let mut v=View::default();v.configure_db(config);v.configure_mapping_source(crate::db_review::MappingSource{path:base.join("map.tsv"),instance:base.clone(),fixtures:base.join("fixtures"),session:None});
        v.enable_mapping_write_lab();v.result=Some((Panel::Library,Ok(Review::FileMappings(vec![]))));assert!(v.action(Panel::Library,Command::EditMappings).is_none());
        v.enable_mapping_edit_lab();assert!(v.apply(Panel::Library,v.revision,Command::EditMappings).0);
        let rev=v.mapping_input_token(Panel::Library).ok_or_else(||io::Error::other("token"))?;
        assert!(v.mapping_key(Panel::Library,rev,crate::Key::Paste("rust-ai-project-files-v1\n")));assert!(!v.mapping_key(Panel::Library,rev,crate::Key::Insert("stale")));
        assert!(v.action(Panel::Library,Command::SaveMappings).is_none());assert!(v.action(Panel::Library,Command::ReviewMappingDraft).is_some());
        assert!(v.apply(Panel::Library,v.revision,Command::DiscardMappings).0);assert!(v.mapping_input_token(Panel::Library).is_none());Ok(())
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
