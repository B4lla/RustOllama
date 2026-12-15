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
enum Review{
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    HistoryIpc(crate::history_ipc::Snapshot),
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    HistoryGrants(crate::history_ipc::GrantSnapshot),
    #[cfg(all(target_os="linux",feature="marketplace-cache"))]
    Marketplace(crate::marketplace_review::Snapshot),
    #[cfg(all(target_os="linux",feature="download-review"))]
    Downloads(crate::download_review::Snapshot),
    #[cfg(all(target_os="linux",feature="context-checkpoint"))]
    ContextCheckpoint(crate::context_checkpoint::Snapshot),
    #[cfg(all(target_os="linux",feature="agent-status"))]
    AgentStatus(crate::agent_status::Snapshot),
    Manifest(Manifest),Provider(ProviderReview),Context(crate::planning_review::ContextReview),Agents(crate::planning_review::AgentReview),Browser(crate::browser_review::Snapshot),ModelCatalog(crate::model_catalog_review::Snapshot),
    #[cfg(feature="local-resources")]
    Resources(crate::local_resources::Snapshot),
    #[cfg(all(target_os="linux",feature="offline-db"))]
    Database(ai_persistence::OfflineSnapshot),
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    Schedule(crate::schedule_review::Snapshot),
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    Credentials(crate::product_credentials_view::Snapshot),
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    ClaudeProfiles(crate::product_credentials_view::NativeProfiles),
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    ClaudeDiagnostic{profile:String,result:Result<crate::product_credentials_view::DiagnosticReview,Failure>},
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    ClaudeNativePrepared(Result<crate::claude_native_terminal::Prepared,Failure>),
}
struct Pending{panel:Panel,cancel:Arc<AtomicBool>,rx:Receiver<Result<Review,Failure>>}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Command{Read,Poll,Cancel,HistoryIpcRead,HistoryIpcNext,HistoryIpcPrevious,HistoryIpcRefresh,HistoryIpcAfterLast,HistoryIpcOpenMatch,HistoryIpcMessagePrevious,HistoryIpcMessageNext,HistoryIpcBodyPrevious,HistoryIpcBodyNext,HistoryIpcMessageClose,HistoryIpcReadReceipt,HistoryIpcAfterReceipt,HistoryIpcGrants,HistoryIpcAdoptGrants,HistoryChatPrevious,HistoryChatNext,HistoryChatSelect(u8),HistoryDraftCheckpoint(crate::ComposerToken,crate::HistoryTitleToken,bool),HistoryIpcStage(crate::ComposerToken),HistoryIpcConfirmSave,HistoryIpcRetrySave,HistoryIpcPollSave,HistoryIpcCancelReview,HistoryIpcAckSave,HistoryAdminDescribe,HistoryAdminCreate(crate::HistoryTitleToken),HistoryAdminRename(crate::HistoryTitleToken),HistoryAdminDelete,HistoryAdminConfirm,HistoryAdminCancel,HistoryAdminPoll,PrefReadTheme,PrefReadLanguage,PrefSystem,PrefLight,PrefDark,PrefEnglish,PrefSpanish,PrefClear,PrefConfirm,PrefCancel,PrefPoll,PrefApplyAppearance,AuthStatus,AuthBind,AuthRelease,AuthPropose(u8),AuthWithdraw,AuthConfirmIntent,AuthCancelReview,AuthPoll,Apply,Select(u8),Rollback,Remove,ScheduleNext,ScheduleSelectPrevious,ScheduleSelectNext,ScheduleOccurrences,ScheduleHistory,DbCatalog,DbNext,DbSelectPrevious,DbSelectNext,DbOpenChat,DbWorkspaces,DbOpenWorkspace,DbSelectedPreferences,DbGlobalPreferences,DbExtensionsGlobal,DbExtensionsWorkspace,DbExtensionsSelected,DbProjectTests,DbProjectMemory,DbProjectRoots,DbSnapshots,DbPatches,DbSavedAttachments,DbInstalledModels,DbContextOpen,DbContextLatest,DbContextParent,DbNodes,DbDelegation,DbDistributedDetail,DbApplyAppearance,DbSessions,DbQuestions,DbPendingQuestions,DbToolCalls,DbPendingToolCalls,DbAuthorityDetail,DbProviderAccounts,DbProviderUnrevoked,DbProviderDetail,DbProviderParent,DbProjectChats,DbProjectChatsParent,DbOpenProjectChat,BrowserPrevious,BrowserNext,ModelTagged,ModelPinned,ModelNext,ModelSelectPrevious,ModelSelectNext,ModelVerify,AgentRead,AgentNext,AgentSelectPrevious,AgentSelectNext,AgentDetail,AgentTaskPrevious,AgentTaskNext,CheckpointRead,CheckpointItems,CheckpointEvents,CheckpointPrevious,CheckpointNext,DownloadRead,DownloadNext,MarketRead,MarketAll,MarketFilterA,MarketFilterB,MarketPrevious,MarketNext,ProviderPrevious,ProviderNext,CredentialsNextPage,CredentialsPreviousPage,CredentialsRefresh,CredentialsStatus,CredentialsCurrent,CredentialsExact,CredentialsPublished,CredentialsClaudeProfiles,CredentialsClaudeDiagnostic,ClaudeNativePrepare(u8),ClaudeNativeLaunch,ClaudeNativePoll,ClaudeNativeCancel,CredentialsOpenCodex,CredentialsOpenClaude}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Notice{Failed,MetadataChanged}
#[derive(Default)]
pub(crate) struct View{
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    history_ipc:Option<crate::history_ipc::Config>,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    history_outbox:crate::history_ipc::Outbox,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    parked_history_outboxes:std::collections::BTreeMap<String,crate::history_ipc::Outbox>,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    history_admin:crate::history_ipc::admin::Admin,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    history_catalog_observation:Option<crate::history_ipc::GrantSnapshot>,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    preferences_ipc:Option<crate::preferences_ipc::Config>,
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    preferences_view:crate::preferences_ipc::View,
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    provider_auth_ipc:Option<crate::provider_auth_ipc::Config>,
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    provider_auth_view:crate::provider_auth_ipc::View,
    config:Option<Config>,planning:Option<PlanningConfig>,browser:Option<crate::browser_review::Config>,model_catalog:Option<PathBuf>,model_selected:Option<usize>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    db:Option<crate::db_review::Config>,
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    schedule:Option<crate::schedule_review::Config>,
    #[cfg(all(target_os="linux",feature="agent-status"))]
    agent_status:Option<crate::agent_status::Config>,
    agent_selected:Option<usize>,agent_offset:usize,
    #[cfg(all(target_os="linux",feature="context-checkpoint"))]
    context_checkpoint:Option<crate::context_checkpoint::Config>,
    checkpoint_events:bool,checkpoint_offset:usize,
    #[cfg(all(target_os="linux",feature="download-review"))]
    downloads:Option<crate::download_review::Config>,
    #[cfg(all(target_os="linux",feature="marketplace-cache"))]
    marketplace:Option<crate::marketplace_review::Config>,
    market_filter:u8,market_offset:usize,
    schedule_selected:Option<usize>,db_selected:Option<usize>,db_appearance_applied:bool,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    credentials:Option<PathBuf>,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    claude_diagnostic_profile:Option<String>,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    credential_diagnostic:Option<crate::product_credentials_view::DiagnosticReview>,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    credential_diagnostic_pending:bool,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    claude_native_terminal:crate::claude_native_terminal::View,
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    native_prepare_pending:bool,
    provider_selected:Option<usize>,
    revision:u64,pending:Option<Pending>,result:Option<(Panel,Result<Review,Failure>)>,
    poll_ticket:u64,poll_armed:Option<u64>,
    manager:Option<ConnectorManager>,previous:BTreeMap<String,Manifest>,selected:Option<u8>,
}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn seed(slot:u8)->Option<&'static str>{connectors::INITIAL_CATALOG.get(usize::from(slot)).copied()}
impl View{
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn configure_credentials(&mut self,dir:PathBuf){self.credentials=Some(dir);self.clear_credential_diagnostic();}
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn configure_claude_diagnostic(&mut self,profile:String){self.claude_diagnostic_profile=Some(profile);self.clear_credential_diagnostic();}
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn configure_claude_native_terminal(&mut self,c:crate::claude_native_terminal::Config){
        self.claude_native_terminal.configure(c);
    }
    fn clear_credential_diagnostic(&mut self){
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {self.credential_diagnostic=None;self.claude_native_terminal.clear_review();}
    }
    pub(crate) fn native_terminal_close_state(&self)->Option<(u64,u8,bool)>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            if self.native_prepare_pending{return Some((self.revision,1,false));}
            self.claude_native_terminal.close_state().map(|(phase,running)|(self.revision,phase,running))
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {None}
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn native_terminal_profile(&self,operation:crate::claude_native_terminal::Operation)->Option<&str>{
        use crate::claude_native_terminal::Operation;
        if matches!(operation,Operation::Create|Operation::ReviewRelease|Operation::Inventory){
            return self.claude_native_terminal.fallback_profile();
        }
        if matches!(operation,Operation::RevokeLocal|Operation::ReconcileLocalRevoke){
            let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return None;};
            return page.revocation_profile(self.provider_selected?,operation==Operation::ReconcileLocalRevoke);
        }
        if let Some((Panel::Providers,Ok(Review::ClaudeProfiles(page))))=&self.result{
            return page.diagnostic_profile(self.provider_selected?);
        }
        if self.provider_selected.is_some(){
            if operation==Operation::Forget{return None;}
            let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return None;};
            return page.diagnostic_profile(self.provider_selected?);
        }
        // Only the independently configured explicit fallback is eligible
        // without a selection; the daemon still rechecks canonical state.
        self.claude_native_terminal.fallback_profile()
    }
    fn native_terminal_available(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            if !self.credentials_panel(p)||!self.claude_native_terminal.configured(){return false;}
            use crate::claude_native_terminal::Operation;
            match c{
                Command::ClaudeNativePrepare(code)=>self.pending.is_none()&&Operation::from_code(code).is_some_and(|op|
                    self.claude_native_terminal.can_prepare_operation(op)&&self.native_terminal_profile(op).is_some()),
                Command::ClaudeNativeLaunch=>self.pending.is_none()&&self.claude_native_terminal.ready().is_some_and(|r|
                    self.native_terminal_profile(r.operation())==Some(r.profile())),
                Command::ClaudeNativePoll=>self.claude_native_terminal.pending(),
                Command::ClaudeNativeCancel=>self.claude_native_terminal.has_review(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=(p,c);false}
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn retire_native_inventory(&mut self){
        self.clear_credential_diagnostic();
        if self.result.as_ref().is_some_and(|(p,_)|*p==Panel::Providers){self.result=None;self.provider_selected=None;}
        if let Some(p)=self.pending.as_ref().filter(|p|p.panel==Panel::Providers){p.cancel.store(true,Ordering::Release);}
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn collect_native_terminal(&mut self)->bool{
        if !self.claude_native_terminal.poll(){return false;}
        self.retire_native_inventory();true
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn diagnostic_target(&self)->Option<&str>{
        // A visible native catalogue must use its selected exact profile,
        // never silently fall back to another explicit or registered identity.
        if let Some((Panel::Providers,Ok(Review::ClaudeProfiles(page))))=&self.result{
            return page.diagnostic_profile(self.provider_selected?);
        }
        if let Some(profile)=self.claude_diagnostic_profile.as_deref(){return Some(profile);}
        let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return None;};
        page.diagnostic_profile(self.provider_selected?)
    }
    fn credentials_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {p==Panel::Providers&&self.credentials.is_some()}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=p;false}
    }
    pub(crate) fn live_provider_panel(&self,p:Panel)->bool{self.auth_panel(p)||self.credentials_panel(p)}
    fn credentials_available(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            if !self.credentials_panel(p)||self.pending.is_some(){return false;}
            if matches!(c,Command::CredentialsStatus|Command::CredentialsCurrent|Command::CredentialsClaudeProfiles){return true;}
            if c==Command::CredentialsPublished{return self.published_lookup().is_some();}
            if c==Command::CredentialsClaudeDiagnostic{return self.diagnostic_target().is_some();}
            if let Some((Panel::Providers,Ok(Review::ClaudeProfiles(page))))=&self.result{
                return match c{
                    Command::CredentialsNextPage=>page.next_page().is_some(),
                    Command::CredentialsPreviousPage=>page.previous_page().is_some(),
                    Command::CredentialsRefresh=>true,
                    _=>false,
                };
            }
            let Some((Panel::Providers,Ok(Review::Credentials(r))))=&self.result else{return false;};
            match c{
                Command::CredentialsNextPage=>r.next_page().is_some(),
                Command::CredentialsPreviousPage=>r.previous_page().is_some(),
                Command::CredentialsRefresh=>true,
                Command::CredentialsExact=>self.provider_selected.and_then(|i|r.exact_selected(i)).is_some(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=(p,c);false}
    }
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    pub(crate) fn configure_schedule(&mut self,c:crate::schedule_review::Config){self.schedule=Some(c);}
    fn schedule_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="project-scheduler"))]
        {p==Panel::Jobs && self.schedule.is_some()}
        #[cfg(not(all(target_os="linux",feature="project-scheduler")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    fn schedule_snapshot(&self)->Option<&crate::schedule_review::Snapshot>{
        if let Some((Panel::Jobs,Ok(Review::Schedule(page))))=&self.result{Some(page)}else{None}
    }
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    fn schedule_query(&self,c:Command)->Option<crate::schedule_review::Query>{
        use crate::schedule_review::Query;
        match c{
            Command::Read=>Some(Query::Jobs(None)),
            Command::ScheduleNext=>self.schedule_snapshot()?.next(),
            Command::ScheduleHistory=>Some(Query::History(0)),
            Command::ScheduleOccurrences=>Some(Query::Occurrences{job:self.schedule_snapshot()?.job_at(self.schedule_selected?)?.to_owned(),after:None}),
            _=>None,
        }
    }
    fn schedule_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="project-scheduler"))]
        { match c{
            Command::ScheduleSelectPrevious=>self.schedule_selected.is_some_and(|i|i>0&&self.schedule_snapshot().is_some_and(|p|i<p.job_count())),
            Command::ScheduleSelectNext=>self.schedule_snapshot().is_some_and(|p|self.schedule_selected.map_or(0,|i|i.saturating_add(1))<p.job_count()),
            _=>self.schedule_query(c).is_some(),
        } }
        #[cfg(not(all(target_os="linux",feature="project-scheduler")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn configure_db(&mut self,c:crate::db_review::Config){self.db=Some(c);}
    fn database_panel(&self,p:Panel)->bool{
        if self.live_provider_panel(p){return false;}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        { self.db.is_some() && crate::db_review::supports(p) }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        { let _=p;false }
    }
    fn sessions_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.db.is_some()&&matches!(p,Panel::Library|Panel::Providers|Panel::Context)}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn db_snapshot(&self,p:Panel)->Option<&ai_persistence::OfflineSnapshot>{
        if let Some((origin,Ok(Review::Database(snapshot))))=&self.result{if *origin==p{return Some(snapshot);}}None
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn db_request(&self,p:Panel,c:Command)->Option<ai_persistence::OfflineRequest>{
        use ai_persistence::{OfflineRequest,offline_authority::Query};
        let config=self.db.as_ref()?;
        match c{
            Command::Read if p==Panel::Chat=>{
                // Return from an authority view to its own conversation,
                // rather than silently reopening the startup conversation.
                if let Some(s)=self.db_snapshot(p){
                    if let Some(chat)=crate::db_review::authority_chat(s){
                        return Some(OfflineRequest::Chat{chat:chat.clone(),after:0});
                    }
                }
                config.request(p)
            }
            Command::Read=>config.request(p),
            Command::DbCatalog if p==Panel::Chat=>Some(OfflineRequest::Conversations{after:None}),
            Command::DbNext if matches!(p,Panel::Chat|Panel::Library|Panel::Providers|Panel::Settings|Panel::Cluster|Panel::Agents|Panel::Context)=>crate::db_review::next(self.db_snapshot(p)?),
            Command::DbNodes if p==Panel::Cluster=>Some(OfflineRequest::Nodes{query:ai_persistence::offline_distributed::NodeQuery::Catalog{after:None}}),
            Command::DbDelegation if matches!(p,Panel::Chat|Panel::Agents)=>{
                let chat=if p==Panel::Chat{match self.db_snapshot(p){Some(s)=>crate::db_review::authority_chat(s)?.clone(),None if self.result.is_none()=>config.chat().clone(),None=>return None}}else{config.chat().clone()};
                Some(OfflineRequest::Delegation{chat,query:ai_persistence::offline_distributed::DelegationQuery::Catalog{after:None}})
            }
            Command::DbDistributedDetail if matches!(p,Panel::Cluster|Panel::Chat|Panel::Agents)=>crate::db_review::distributed_detail(self.db_snapshot(p)?,self.db_selected?),
            Command::DbContextOpen if p==Panel::Context=>{
                let ai_persistence::PreferenceScope::Session(session)=crate::db_review::selected_scope(self.db_snapshot(p)?,self.db_selected?)? else{return None;};
                Some(OfflineRequest::Context{session,revision:None,offset:0})
            }
            Command::DbContextLatest|Command::DbContextParent if p==Panel::Context=>{
                let ai_persistence::OfflineSnapshot::Context{view}=self.db_snapshot(p)? else{return None;};
                let revision=if c==Command::DbContextParent{Some(view.revision.as_ref()?.parent?)}else{None};
                Some(OfflineRequest::Context{session:view.session.clone(),revision,offset:0})
            }
            Command::DbSessions if self.sessions_panel(p)=>Some(OfflineRequest::Sessions{after:None}),
            Command::DbProviderAccounts|Command::DbProviderUnrevoked if p==Panel::Providers=>Some(OfflineRequest::Providers{
                query:ai_persistence::offline_providers::Query::Accounts{unrevoked_only:c==Command::DbProviderUnrevoked,after:None}}),
            Command::DbProviderDetail if p==Panel::Providers=>crate::db_review::provider_detail(self.db_snapshot(p)?,self.db_selected?),
            Command::DbProviderParent if p==Panel::Providers=>crate::db_review::provider_parent(self.db_snapshot(p)?),
            Command::DbQuestions|Command::DbPendingQuestions|Command::DbToolCalls|Command::DbPendingToolCalls if p==Panel::Chat=>{
                // Never fall back to the startup chat when another catalog
                // result is visible. Open that conversation explicitly first.
                let chat=match self.db_snapshot(p){
                    Some(s)=>crate::db_review::authority_chat(s)?.clone(),
                    None if self.result.is_none()=>config.chat().clone(),
                    None=>return None,
                };
                let query=match c{
                    Command::DbQuestions|Command::DbPendingQuestions=>Query::Questions{pending_only:c==Command::DbPendingQuestions,after:None},
                    _=>Query::Calls{pending_only:c==Command::DbPendingToolCalls,after:None},
                };
                Some(OfflineRequest::Authority{chat,query})
            }
            Command::DbAuthorityDetail if p==Panel::Chat=>crate::db_review::authority_detail(self.db_snapshot(p)?,self.db_selected?),
            Command::DbOpenChat if p==Panel::Chat=>Some(OfflineRequest::Chat{chat:crate::db_review::conversation_at(self.db_snapshot(p)?,self.db_selected?)?.clone(),after:0}),
            Command::DbWorkspaces if p==Panel::Library=>Some(OfflineRequest::Workspaces{after:None}),
            Command::DbProjectChats if p==Panel::Library=>Some(OfflineRequest::ProjectConversations{project:crate::db_review::project_at(self.db_snapshot(p)?,self.db_selected?)?.id.clone(),after:None}),
            Command::DbProjectChatsParent if p==Panel::Library=>{
                let ai_persistence::OfflineSnapshot::ProjectConversations{workspace,..}=self.db_snapshot(p)? else{return None;};
                Some(OfflineRequest::Projects{workspace:workspace.clone(),after:None})
            }
            Command::DbOpenWorkspace if p==Panel::Library=>Some(OfflineRequest::Projects{workspace:crate::db_review::workspace_at(self.db_snapshot(p)?,self.db_selected?)?.id.clone(),after:None}),
            Command::DbSelectedPreferences if p==Panel::Library=>Some(OfflineRequest::Preferences{scope:crate::db_review::selected_scope(self.db_snapshot(p)?,self.db_selected?)?}),
            Command::DbProjectRoots if p==Panel::Library=>{
                let project=crate::db_review::project_at(self.db_snapshot(p)?,self.db_selected?)?.id.clone();
                Some(OfflineRequest::ProjectRoots{project,after:None})
            }
            Command::DbSnapshots|Command::DbPatches if p==Panel::Library=>{
                let ai_persistence::PreferenceScope::Workspace(workspace)=crate::db_review::selected_scope(self.db_snapshot(p)?,self.db_selected?)? else{return None;};
                if c==Command::DbSnapshots{Some(OfflineRequest::SnapshotLeases{workspace,after:None})}
                else{Some(OfflineRequest::PatchBundles{workspace,after:None})}
            }
            Command::DbSavedAttachments if p==Panel::Library=>{
                let scope=crate::db_review::selected_scope(self.db_snapshot(p)?,self.db_selected?)?;
                Some(OfflineRequest::SavedAttachments{scope,after:None})
            }
            Command::DbInstalledModels if p==Panel::Library=>Some(OfflineRequest::InstalledModels{after:None}),
            Command::DbProjectTests|Command::DbProjectMemory if p==Panel::Library=>{
                let project=crate::db_review::project_at(self.db_snapshot(p)?,self.db_selected?)?.id.clone();
                if c==Command::DbProjectTests{Some(OfflineRequest::TestJobs{project,after:None})}
                else{Some(OfflineRequest::ProjectMemory{project,consent:None,after:None})}
            }
            Command::DbExtensionsGlobal if p==Panel::Settings=>Some(OfflineRequest::Extensions{scope:ai_persistence::PreferenceScope::Global,after:None}),
            Command::DbExtensionsWorkspace if p==Panel::Settings=>Some(OfflineRequest::Extensions{scope:ai_persistence::PreferenceScope::Workspace(config.workspace().clone()),after:None}),
            Command::DbExtensionsSelected if p==Panel::Library=>{
                let scope=crate::db_review::selected_scope(self.db_snapshot(p)?,self.db_selected?)?;
                if matches!(scope,ai_persistence::PreferenceScope::Session(_)){return None;}
                Some(OfflineRequest::Extensions{scope,after:None})
            }
            Command::DbGlobalPreferences if p==Panel::Settings=>Some(OfflineRequest::Preferences{scope:ai_persistence::PreferenceScope::Global}),
            _=>None,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn db_appearance(&self,p:Panel)->Option<(Option<crate::Theme>,Option<Locale>)>{
        if self.db_appearance_applied||!matches!(p,Panel::Library|Panel::Settings){return None;}
        crate::db_review::appearance(self.db_snapshot(p)?)
    }
    pub(crate) fn take_db_appearance(&mut self,p:Panel,revision:u64)->Option<(Option<crate::Theme>,Option<Locale>)>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if self.action(p,Command::DbApplyAppearance)!=Some(Action::ServiceReview{panel:p,revision,command:Command::DbApplyAppearance}){return None;}
            let appearance=self.db_appearance(p)?;
            if !self.advance(){return None;}
            self.db_appearance_applied=true;Some(appearance)
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,revision);None}
    }
    fn db_available(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        { match c{
            Command::DbSelectPrevious=>self.db_selected.is_some_and(|i|i>0&&self.db_snapshot(p).is_some_and(|s|crate::db_review::selectable(s,i-1))),
            Command::DbSelectNext=>self.db_snapshot(p).is_some_and(|s|crate::db_review::selectable(s,self.db_selected.map_or(0,|i|i.saturating_add(1)))),
            Command::DbApplyAppearance=>self.db_appearance(p).is_some(),
            Command::DbOpenProjectChat=>p==Panel::Library&&self.db_snapshot(p).and_then(|s|crate::db_review::project_chat_at(s,self.db_selected?)).is_some(),
            _=>self.db_request(p,c).is_some(),
        } }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,c);false}
    }
    pub(crate) fn configure(&mut self,c:Config){self.config=Some(c);}
    pub(crate) fn configure_planning(&mut self,c:PlanningConfig){self.planning=Some(c);}
    pub(crate) fn configure_browser(&mut self,c:crate::browser_review::Config){self.browser=Some(c);}
    pub(crate) fn configure_model_catalog(&mut self,root:PathBuf){self.model_catalog=Some(root);}
    #[cfg(all(target_os="linux",feature="agent-status"))]
    pub(crate) fn configure_agent_status(&mut self,c:crate::agent_status::Config){self.agent_status=Some(c);}
    #[cfg(all(target_os="linux",feature="context-checkpoint"))]
    pub(crate) fn configure_context_checkpoint(&mut self,c:crate::context_checkpoint::Config){self.context_checkpoint=Some(c);}
    #[cfg(all(target_os="linux",feature="download-review"))]
    pub(crate) fn configure_download(&mut self,c:crate::download_review::Config){self.downloads=Some(c);}
    #[cfg(all(target_os="linux",feature="marketplace-cache"))]
    pub(crate) fn configure_marketplace(&mut self,c:crate::marketplace_review::Config){self.marketplace=Some(c);}
    fn marketplace_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="marketplace-cache"))]
        {self.marketplace.is_some()&&matches!(p,Panel::Studio|Panel::Models)}
        #[cfg(not(all(target_os="linux",feature="marketplace-cache")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="marketplace-cache"))]
    fn market_snapshot(&self,p:Panel)->Option<&crate::marketplace_review::Snapshot>{
        if let Some((origin,Ok(Review::Marketplace(s))))=&self.result{if *origin==p{return Some(s);}}None
    }
    fn market_available(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="marketplace-cache"))]
        {match c{
            Command::MarketRead=>true,
            Command::MarketAll=>self.market_snapshot(p).is_some()&&self.market_filter!=0,
            Command::MarketFilterA=>self.market_snapshot(p).is_some()&&self.market_filter!=1,
            Command::MarketFilterB=>self.market_snapshot(p).is_some()&&self.market_filter!=2,
            Command::MarketPrevious=>self.market_snapshot(p).is_some_and(|s|s.previous(self.market_filter,self.market_offset).is_some()),
            Command::MarketNext=>self.market_snapshot(p).is_some_and(|s|s.next(self.market_filter,self.market_offset).is_some()),
            _=>false,
        }}
        #[cfg(not(all(target_os="linux",feature="marketplace-cache")))]
        {let _=(p,c);false}
    }
    fn download_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="download-review"))]
        {p==Panel::Models&&self.downloads.is_some()}
        #[cfg(not(all(target_os="linux",feature="download-review")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="download-review"))]
    fn download_query(&self,c:Command)->Option<crate::download_review::Query>{
        match c{
            Command::DownloadRead=>Some(crate::download_review::Query::first()),
            Command::DownloadNext=>match &self.result{
                Some((Panel::Models,Ok(Review::Downloads(s))))=>s.next(),_=>None,
            },
            _=>None,
        }
    }
    fn download_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="download-review"))]
        {self.download_query(c).is_some()}
        #[cfg(not(all(target_os="linux",feature="download-review")))]
        {let _=c;false}
    }
    fn checkpoint_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="context-checkpoint"))]
        {p==Panel::Context&&self.context_checkpoint.is_some()}
        #[cfg(not(all(target_os="linux",feature="context-checkpoint")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="context-checkpoint"))]
    fn checkpoint_snapshot(&self)->Option<&crate::context_checkpoint::Snapshot>{
        if let Some((Panel::Context,Ok(Review::ContextCheckpoint(s))))=&self.result{Some(s)}else{None}
    }
    fn checkpoint_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="context-checkpoint"))]
        {match c{
            Command::CheckpointRead=>true,
            Command::CheckpointItems=>self.checkpoint_snapshot().is_some()&&self.checkpoint_events,
            Command::CheckpointEvents=>self.checkpoint_snapshot().is_some()&&!self.checkpoint_events,
            Command::CheckpointPrevious=>self.checkpoint_snapshot().is_some_and(|s|s.previous(self.checkpoint_events,self.checkpoint_offset).is_some()),
            Command::CheckpointNext=>self.checkpoint_snapshot().is_some_and(|s|s.next(self.checkpoint_events,self.checkpoint_offset).is_some()),
            _=>false,
        }}
        #[cfg(not(all(target_os="linux",feature="context-checkpoint")))]
        {let _=c;false}
    }
    fn agent_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="agent-status"))]
        {p==Panel::Agents&&self.agent_status.is_some()}
        #[cfg(not(all(target_os="linux",feature="agent-status")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="agent-status"))]
    fn agent_snapshot(&self)->Option<&crate::agent_status::Snapshot>{
        if let Some((Panel::Agents,Ok(Review::AgentStatus(s))))=&self.result{Some(s)}else{None}
    }
    #[cfg(all(target_os="linux",feature="agent-status"))]
    fn agent_query(&self,c:Command)->Option<crate::agent_status::Query>{
        use crate::agent_status::Query;
        match c{
            Command::AgentRead=>Some(Query::Index(None)),
            Command::AgentNext=>self.agent_snapshot()?.next(),
            Command::AgentDetail=>Some(Query::Run(self.agent_snapshot()?.key(self.agent_selected?)?.to_owned())),
            _=>None,
        }
    }
    fn agent_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="agent-status"))]
        {match c{
            Command::AgentSelectPrevious=>self.agent_selected.is_some_and(|i|i>0&&self.agent_snapshot().is_some_and(|s|i<s.count())),
            Command::AgentSelectNext=>self.agent_snapshot().is_some_and(|s|self.agent_selected.map_or(0,|i|i.saturating_add(1))<s.count()),
            Command::AgentTaskPrevious=>self.agent_snapshot().is_some_and(|s|s.previous_task(self.agent_offset).is_some()),
            Command::AgentTaskNext=>self.agent_snapshot().is_some_and(|s|s.next_task(self.agent_offset).is_some()),
            _=>self.agent_query(c).is_some(),
        }}
        #[cfg(not(all(target_os="linux",feature="agent-status")))]
        {let _=c;false}
    }
    fn model_panel(&self,p:Panel)->bool{p==Panel::Models&&self.model_catalog.is_some()}
    fn model_snapshot(&self)->Option<&crate::model_catalog_review::Snapshot>{
        if let Some((Panel::Models,Ok(Review::ModelCatalog(s))))=&self.result{Some(s)}else{None}
    }
    fn model_query(&self,c:Command)->Option<crate::model_catalog_review::Query>{
        use crate::model_catalog_review::{Filter,Query};
        match c{
            Command::Read=>Some(Query::first(Filter::All)),
            Command::ModelTagged=>Some(Query::first(Filter::Tagged)),
            Command::ModelPinned=>Some(Query::first(Filter::Pinned)),
            Command::ModelNext=>self.model_snapshot()?.next(),
            Command::ModelVerify=>self.model_snapshot()?.verify(self.model_selected?),
            _=>None,
        }
    }
    fn model_available(&self,c:Command)->bool{match c{
        Command::ModelSelectPrevious=>self.model_selected.is_some_and(|i|i>0&&self.model_snapshot().is_some_and(|s|i<s.count())),
        Command::ModelSelectNext=>self.model_snapshot().is_some_and(|s|self.model_selected.map_or(0,|i|i.saturating_add(1))<s.count()),
        _=>self.model_query(c).is_some(),
    }}
    fn path(&self,p:Panel)->Option<&PathBuf>{match p{
        Panel::Models=>self.model_catalog.as_ref(),
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        Panel::Providers if self.credentials.is_some()=>self.credentials.as_ref(),
            #[cfg(all(target_os="linux",feature="offline-db"))]
        Panel::Chat|Panel::Library|Panel::Settings=>Some(self.db.as_ref()?.path()),
        #[cfg(all(target_os="linux",feature="offline-db"))]
        Panel::Providers if self.db.is_some()=>Some(self.db.as_ref()?.path()),
        #[cfg(all(target_os="linux",feature="project-scheduler"))]
        Panel::Jobs=>Some(self.schedule.as_ref()?.path()),
        Panel::Browser=>Some(self.browser.as_ref()?.path()),
        Panel::Context=>self.planning.as_ref()?.context.as_ref(),Panel::Agents=>self.planning.as_ref()?.agents.as_ref(),
        _=>self.config.as_ref()?.path(p)}}
    fn browser_start(&self,c:Command)->Option<usize>{
        if self.browser.is_none(){return None;}
        if c==Command::Read{return Some(1);}
        let Some((Panel::Browser,Ok(Review::Browser(page))))=&self.result else{return None;};
        match c{Command::BrowserPrevious=>page.previous(),Command::BrowserNext=>page.next(),_=>None}
    }
    fn local_panel(p:Panel)->bool{cfg!(feature="local-resources")&&matches!(p,Panel::Cluster|Panel::Performance)}
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn configure_history_ipc(&mut self,c:crate::history_ipc::Config)->io::Result<()>{
        use crate::history_ipc::Outbox;
        if self.history_ipc.is_some(){return Err(io::Error::other("history configuration already attached"));}
        let active=Outbox::recover(&c)?;
        let mut parked=std::collections::BTreeMap::new();
        if c.checkpoint_enabled(){
            for chat in c.chats().iter().filter(|chat|*chat!=c.chat()){
                let target=c.for_chat(chat).ok_or_else(||io::Error::other("history grant missing"))?;
                let out=Outbox::recover(&target)?;
                if !out.idle(){parked.insert(chat.as_str().to_owned(),out);}
            }
        }
        self.history_outbox=active;self.parked_history_outboxes=parked;self.history_ipc=Some(c);Ok(())
    }
    fn history_ipc_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {p==Panel::Chat&&self.history_ipc.is_some()}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    fn history_ipc_cursor(&self,c:Command)->Option<crate::history_ipc::PageQuery>{
        use crate::history_ipc::{PageMove,PageQuery};
        let config=self.history_ipc.as_ref()?;
        if c==Command::HistoryIpcRead{return Some(PageQuery::first());}
        let Some((Panel::Chat,Ok(Review::HistoryIpc(s))))=&self.result else{return None;};
        s.page(config,match c{
            Command::HistoryIpcNext=>PageMove::Next,Command::HistoryIpcPrevious=>PageMove::Previous,
            Command::HistoryIpcRefresh=>PageMove::Refresh,Command::HistoryIpcAfterLast=>PageMove::AfterLast,Command::HistoryIpcOpenMatch=>PageMove::OpenMatch,_=>return None,
        })
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    fn history_detail_move(c:Command)->Option<crate::history_ipc::DetailMove>{
        use crate::history_ipc::DetailMove;
        Some(match c{
            Command::HistoryIpcMessagePrevious=>DetailMove::PreviousMessage,Command::HistoryIpcMessageNext=>DetailMove::NextMessage,
            Command::HistoryIpcBodyPrevious=>DetailMove::PreviousBody,Command::HistoryIpcBodyNext=>DetailMove::NextBody,
            Command::HistoryIpcMessageClose=>DetailMove::Close,_=>return None,
        })
    }
    fn history_detail_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {if let (Some((Panel::Chat,Ok(Review::HistoryIpc(s)))),Some(m))=(&self.result,Self::history_detail_move(c)){s.can_detail(m)}else{false}}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    fn history_detail_command(&mut self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {if let (Some((Panel::Chat,Ok(Review::HistoryIpc(s)))),Some(m))=(&mut self.result,Self::history_detail_move(c)){s.detail(m)}else{false}}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn stage_history_save(&mut self,p:Panel,revision:u64,token:crate::ComposerToken,body:&str)->bool{
        if self.action(p,Command::HistoryIpcStage(token))!=Some(Action::ServiceReview{panel:p,revision,command:Command::HistoryIpcStage(token)}){return false;}
        let Some(config)=self.history_ipc.as_ref()else{return false;};
        if !self.history_outbox.stage(config,token,body){return false;}self.history_admin.invalidate_observation();self.advance()
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn stage_history_admin(&mut self,p:Panel,revision:u64,c:Command,title:&str)->bool{
        use crate::history_ipc::admin::Edit;
        if self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c}){return false;}
        let edit=match c{Command::HistoryAdminCreate(_)=>Edit::Create,Command::HistoryAdminRename(_)=>Edit::Rename,_=>return false};
        let Some(config)=self.history_ipc.as_ref()else{return false;};
        if !self.history_admin.stage(config,edit,Some(title)){return false;}self.advance()
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_title_editable(&self)->bool{
        self.history_ipc.is_some()&&self.history_outbox.idle()&&!self.history_admin.busy()&&self.pending.is_none()
    }
    fn history_admin_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            use crate::history_ipc::admin::Edit;
            if !self.history_outbox.idle(){return false;}
            match c{
                Command::HistoryAdminDescribe=>self.history_admin.can_describe(),
                Command::HistoryAdminCreate(_)=>self.history_admin.can_stage(Edit::Create),
                Command::HistoryAdminRename(_)=>self.history_admin.can_stage(Edit::Rename),
                Command::HistoryAdminDelete=>self.history_admin.can_stage(Edit::Delete),
                Command::HistoryAdminConfirm|Command::HistoryAdminCancel=>self.history_admin.reviewing(),
                Command::HistoryAdminPoll=>self.history_admin.running(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    fn history_admin_command(&mut self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            use crate::history_ipc::admin::Edit;
            let Some(config)=self.history_ipc.as_ref()else{return false;};
            let changed=match c{
                Command::HistoryAdminDescribe=>self.history_admin.describe(config),
                Command::HistoryAdminDelete=>self.history_admin.stage(config,Edit::Delete,None),
                Command::HistoryAdminConfirm=>self.history_admin.confirm(config),
                Command::HistoryAdminCancel=>self.history_admin.cancel(),
                Command::HistoryAdminPoll=>self.history_admin.poll(),
                _=>false,
            };
            if changed&&matches!(c,Command::HistoryAdminConfirm|Command::HistoryAdminPoll){self.invalidate_active_history();self.history_catalog_observation=None;}
            if changed&&self.history_admin.running(){self.poll_armed=None;}
            changed
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    fn history_save_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            match c{
                Command::HistoryIpcStage(token)=>!self.history_admin.busy()&&self.history_outbox.can_stage(token)&&self.history_ipc.as_ref().is_some_and(|config|
                    matches!(&self.result,Some((Panel::Chat,Ok(Review::HistoryIpc(r)))) if r.matches(config))),
                Command::HistoryIpcConfirmSave=>self.history_outbox.reviewing(),
                Command::HistoryIpcRetrySave=>self.history_outbox.uncertain(),
                Command::HistoryIpcPollSave=>self.history_outbox.running(),
                Command::HistoryIpcCancelReview=>self.history_outbox.reviewing(),
                Command::HistoryIpcAckSave=>self.history_outbox.saved(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    fn history_save_command(&mut self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            let changed=match c{
                Command::HistoryIpcConfirmSave|Command::HistoryIpcRetrySave=>self.history_ipc.as_ref().is_some_and(|config|self.history_outbox.start(config,c==Command::HistoryIpcRetrySave)),
                Command::HistoryIpcPollSave=>self.history_outbox.poll(),
                Command::HistoryIpcCancelReview=>self.history_outbox.discard_review(),
                Command::HistoryIpcAckSave=>self.history_ipc.as_ref().is_some_and(|c|self.history_outbox.acknowledge(c)),
                _=>false,
            };
            if changed&&matches!(c,Command::HistoryIpcConfirmSave|Command::HistoryIpcRetrySave|Command::HistoryIpcPollSave){
                // An accepted write attempt can invalidate any earlier history.
                self.invalidate_active_history();
            }
            if changed&&self.history_outbox.running(){self.poll_armed=None;}
            changed
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_scope(&self)->Option<(&std::path::Path,&str)>{
        let config=self.history_ipc.as_ref()?;
        Some((config.directory(),config.chat().as_str()))
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_selected_chat(&self)->Option<&str>{
        self.history_ipc.as_ref().map(|c|c.chat().as_str())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    fn current_history_snapshot(&self)->Option<&crate::history_ipc::Snapshot>{
        let config=self.history_ipc.as_ref()?;
        let Some((Panel::Chat,Ok(Review::HistoryIpc(page))))=&self.result else{return None;};
        (self.pending.is_none()&&page.matches(config)).then_some(page)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_display(&self)->Option<&crate::Display>{Some(self.current_history_snapshot()?.display())}
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_transcript_token(&self)->Option<crate::ChatToken>{
        self.current_history_snapshot()?;
        (self.revision!=u64::MAX).then_some(crate::ChatToken{generation:self.revision,start:0})
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_sequence(&self,token:crate::ChatToken,index:usize)->Option<u64>{
        if self.history_transcript_token()!=Some(token){return None;}
        self.current_history_snapshot()?.sequence(index)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_copy_original(&self,token:crate::ChatToken,index:usize,expected:&str)->Option<String>{
        if self.history_transcript_token()!=Some(token){return None;}
        self.current_history_snapshot()?.copy_original(index,expected)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_export_selection(&self,token:crate::ChatToken,selection:&crate::chat_review::ChatSelection)->Option<String>{
        if self.history_transcript_token()!=Some(token){return None;}
        self.current_history_snapshot()?.selected_jsonl(selection)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_search(&self,token:crate::ChatToken,query:&str,scope:crate::ChatScope,generation:u64)->io::Result<crate::chat_review::ChatReview>{
        if self.history_transcript_token()!=Some(token){return Err(io::Error::other("stale transcript"));}
        self.current_history_snapshot().ok_or_else(||io::Error::other("no accepted transcript"))?.search(query,scope,generation)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn can_search_conversation(&self,token:crate::ChatToken,query:&str,scope:crate::ChatScope)->bool{
        self.history_transcript_token()==Some(token)&&crate::history_ipc::PageQuery::search(query,scope).is_some()
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn start_conversation_search(&mut self,token:crate::ChatToken,query:&str,scope:crate::ChatScope)->bool{
        if !self.can_search_conversation(token,query,scope){return false;}
        let Some(config)=self.history_ipc.clone()else{return false;};
        let Some(query)=crate::history_ipc::PageQuery::search(query,scope)else{return false;};
        if !self.advance(){return false;}
        self.result=None;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-history-search".into()).spawn(move||{
            let _=tx.send(config.run_page(query,&flag).map(Review::HistoryIpc));
        });
        if worker.is_err(){self.result=Some((Panel::Chat,Err(Failure::Io)));return true;}
        self.poll_armed=None;self.pending=Some(Pending{panel:Panel::Chat,cancel,rx});true
    }
    #[cfg(all(target_os="linux",feature="history-ipc",feature="diagnostic-ipc"))]
    pub(crate) fn codex_saved_receipt(&self)->Option<crate::codex_runtime_view::SavedReceipt>{
        self.history_outbox.receipt(self.history_ipc.as_ref()?)
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_saved_revision(&self)->Option<u64>{self.history_outbox.saved_revision()}
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn restore_history_saved_revision(&mut self,generation:u64,revision:Option<u64>){
        self.history_outbox.restore_saved_revision(generation,revision);
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_chat_list(&self)->Option<&[ai_domain::ConversationId]>{
        self.history_ipc.as_ref().map(|c|c.chats())
    }
    // Only selected-chat operations have controls. A parked worker owns its
    // immutable request and receiver; the shared receipt pump may collect it
    // without changing selection, cancelling, retrying or acknowledging it.
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_pending_label(&self,chat:&str,l:Locale)->Option<&'static str>{
        if self.history_selected_chat()==Some(chat){self.history_outbox.pending_label(l)}
        else{self.parked_history_outboxes.get(chat).and_then(|o|o.pending_label(l))}
    }
    pub(crate) fn history_close_state(&self)->Option<(u64,usize,bool)>{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            if self.history_ipc.is_some(){
                let count=usize::from(!self.history_outbox.idle())+usize::from(self.history_admin.busy())
                    +self.parked_history_outboxes.values().filter(|o|!o.idle()).count();
                if count>0{
                    let running=self.history_outbox.running()||self.history_admin.running()
                        ||self.parked_history_outboxes.values().any(|o|o.running());
                    return Some((self.revision,count,running));
                }
            }
        }
        None
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_checkpoint_encrypted(&self)->bool{
        self.history_ipc.as_ref().is_some_and(|c|c.encrypted_journal())
    }
    fn history_checkpoint_available(&self)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {self.history_ipc.as_ref().is_some_and(|c|c.checkpoint_enabled())&&self.history_title_editable()&&self.parked_history_outboxes.values().all(|o|o.idle())}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn write_history_checkpoint(&mut self,p:Panel,revision:u64,c:Command,entries:&[crate::history_ipc::DraftEntry])->io::Result<()>{
        if self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c})||!self.advance(){
            return Err(io::Error::other("stale draft checkpoint action"));
        }
        let Command::HistoryDraftCheckpoint(_,_,remove)=c else{return Err(io::Error::other("invalid checkpoint action"));};
        let config=self.history_ipc.as_ref().ok_or_else(||io::Error::other("missing history configuration"))?;
        config.write_drafts(if remove{None}else{Some(entries)})
    }
    fn history_switch_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            let Some(config)=self.history_ipc.as_ref()else{return false;};
            !self.history_admin.busy()&&self.pending.is_none()&&
                match c{
                    Command::HistoryChatPrevious=>config.can_switch(false),
                    Command::HistoryChatNext=>config.can_switch(true),
                    Command::HistoryChatSelect(i)=>config.can_select(i),
                    _=>false,
                }
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn switch_history_chat(&mut self,p:Panel,revision:u64,c:Command)->bool{
        if self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c})||!self.history_switch_available(c){return false;}
        let Some(config)=self.history_ipc.as_mut()else{return false;};
        let previous=config.chat().as_str().to_owned();
        let changed=match c{Command::HistoryChatSelect(i)=>config.select(i),Command::HistoryChatNext=>config.switch(true),Command::HistoryChatPrevious=>config.switch(false),_=>false};
        if !changed{return false;}
        self.result=None;self.db_selected=None;self.db_appearance_applied=false;
        self.history_admin=crate::history_ipc::admin::Admin::default();
        let next=self.parked_history_outboxes.remove(config.chat().as_str())
            .unwrap_or_else(||crate::history_ipc::Outbox::empty_for(config));
        let previous_outbox=std::mem::replace(&mut self.history_outbox,next);
        if !previous_outbox.idle()||previous_outbox.saved_revision().is_some(){
            self.parked_history_outboxes.insert(previous,previous_outbox);
        }
        self.advance()
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_tab_label(&self,id:&ai_domain::ConversationId,l:Locale)->String{
        self.history_catalog_observation.as_ref().map_or_else(||id.as_str().escape_default().to_string(),|g|g.tab_label(id,l))
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_catalog_review_visible(&self)->bool{
        matches!(&self.result,Some((Panel::Chat,Ok(Review::HistoryGrants(_)))))
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[cfg(test)]
    pub(crate) fn test_history_catalog(&mut self,raw:&str)->io::Result<()>{
        let config=self.history_ipc.as_ref().ok_or_else(||io::Error::other("missing config"))?;
        let grants=crate::history_ipc::GrantSnapshot::test_observation(config,raw)?;
        if !self.advance(){return Err(io::Error::other("revision exhausted"));}
        self.history_catalog_observation=Some(grants.clone());
        self.result=Some((Panel::Chat,Ok(Review::HistoryGrants(grants))));Ok(())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn history_catalog_candidate(&self)->Option<&[ai_domain::ConversationId]>{
        let config=self.history_ipc.as_ref()?;
        let Some((Panel::Chat,Ok(Review::HistoryGrants(grants))))=&self.result else{return None;};
        let ids=grants.observed();
        if self.pending.is_some()||self.history_admin.busy()||self.revision==u64::MAX
            ||ids==config.chats()||!ids.contains(config.chat())||ids.is_empty(){
            return None;
        }
        if self.parked_history_outboxes.iter().any(|(id,out)|!ids.iter().any(|c|c.as_str()==id)&&(!out.idle()||out.saved_revision().is_some())){return None;}
        Some(ids)
    }
    fn history_catalog_available(&self)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {self.history_catalog_candidate().is_some()}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn adopt_history_catalog(&mut self,p:Panel,revision:u64)->io::Result<Vec<ai_domain::ConversationId>>{
        let invalid=||io::Error::other("stale or blocked conversation catalog");
        if self.action(p,Command::HistoryIpcAdoptGrants)!=Some(Action::ServiceReview{panel:p,revision,command:Command::HistoryIpcAdoptGrants}){return Err(invalid());}
        let Some((Panel::Chat,Ok(Review::HistoryGrants(grants))))=&self.result else{return Err(invalid());};
        let next=self.history_ipc.as_ref().ok_or_else(invalid)?.adopt_catalog(grants)?;
        let ids=next.chats().to_vec();
        if !self.advance(){return Err(invalid());}
        self.history_ipc=Some(next);
        self.parked_history_outboxes.retain(|id,_|ids.iter().any(|c|c.as_str()==id));
        self.result=None;self.history_admin=crate::history_ipc::admin::Admin::default();
        Ok(ids)
    }
    fn history_ipc_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {if c==Command::HistoryIpcGrants{self.history_ipc.is_some()}else if matches!(c,Command::HistoryIpcReadReceipt|Command::HistoryIpcAfterReceipt){self.history_outbox.saved()}else{self.history_ipc_cursor(c).is_some()}}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    pub(crate) fn configure_preferences_ipc(&mut self,c:crate::preferences_ipc::Config){self.preferences_ipc=Some(c);}
    fn preferences_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {p==Panel::Settings&&self.preferences_ipc.is_some()}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=p;false}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    fn preference_edit(c:Command)->Option<crate::preferences_ipc::Edit>{
        use crate::preferences_ipc::Edit;
        Some(match c{Command::PrefSystem=>Edit::System,Command::PrefLight=>Edit::Light,Command::PrefDark=>Edit::Dark,
            Command::PrefEnglish=>Edit::English,Command::PrefSpanish=>Edit::Spanish,Command::PrefClear=>Edit::Clear,_=>return None})
    }
    fn preference_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            let Some(config)=self.preferences_ipc.as_ref()else{return false;};
            match c{
                Command::PrefReadTheme|Command::PrefReadLanguage=>self.preferences_view.can_read(),
                Command::PrefClear=>self.preferences_view.can_clear(config),
                Command::PrefConfirm|Command::PrefCancel=>self.preferences_view.reviewing(),
                Command::PrefPoll=>self.preferences_view.running(),
                Command::PrefApplyAppearance=>self.preferences_view.appearance().is_some(),
                _=>Self::preference_edit(c).is_some_and(|e|self.preferences_view.can_stage(e)),
            }
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    pub(crate) fn take_preference_appearance(&mut self,p:Panel,revision:u64)->Option<(Option<crate::Theme>,Option<Locale>)>{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            if self.action(p,Command::PrefApplyAppearance)!=Some(Action::ServiceReview{panel:p,revision,command:Command::PrefApplyAppearance}){return None;}
            let appearance=self.preferences_view.appearance()?;
            if !self.advance(){return None;}Some(appearance)
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=(p,revision);None}
    }
    fn preference_command(&mut self,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            let Some(config)=self.preferences_ipc.as_ref()else{return false;};
            let changed=match c{
                Command::PrefReadTheme=>self.preferences_view.read(config,"theme"),
                Command::PrefReadLanguage=>self.preferences_view.read(config,"language"),
                Command::PrefConfirm=>self.preferences_view.confirm(config),
                Command::PrefCancel=>self.preferences_view.cancel(),
                Command::PrefPoll=>self.preferences_view.poll(),
                _=>Self::preference_edit(c).is_some_and(|e|self.preferences_view.stage(config,e)),
            };
            if changed&&self.preferences_view.running(){self.poll_armed=None;}
            changed
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {let _=c;false}
    }
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    pub(crate) fn configure_provider_auth_ipc(&mut self,c:crate::provider_auth_ipc::Config){self.provider_auth_view.configure(&c);self.provider_auth_ipc=Some(c);}
    pub(crate) fn auth_panel(&self,p:Panel)->bool{self.provider_auth_panel(p)}
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    pub(crate) fn arm_auth_poll(&mut self)->Option<u64>{
        self.provider_auth_ipc.as_ref()?;self.provider_auth_view.arm_poll()
    }
    #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
    pub(crate) fn wake_auth_poll(&mut self,sequence:u64)->bool{
        if self.provider_auth_ipc.is_none()||self.revision==u64::MAX||!self.provider_auth_view.wake_poll(sequence){return false;}
        self.advance()
    }
    pub(crate) fn auth_close_state(&self)->Option<(u64,u8,bool)>{
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        {self.provider_auth_ipc.as_ref()?;self.provider_auth_view.close_state().map(|(phase,running)|(self.revision,phase,running))}
        #[cfg(not(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc"))))]
        {None}
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn published_lookup(&self)->Option<ai_ipc::product_credentials::Request>{
        let auth=self.provider_auth_ipc.as_ref()?;
        if auth.directory()!=self.credentials.as_deref()?{return None;}
        let (account,epoch)=self.provider_auth_view.published_account()?;
        crate::product_credentials_view::exact(account,epoch)
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn published_inventory_line(&self,l:Locale)->Option<String>{
        let auth=self.provider_auth_ipc.as_ref()?;
        let dir=self.credentials.as_deref()?;
        let (account,epoch)=self.provider_auth_view.published_account()?;
        let same=auth.directory()==dir;
        if !same{return Some(tr(l,"Published account and inventory use different configured endpoints; no correlation.","Cuenta publicada e inventario usan destinos configurados distintos; sin correlación.").into());}
        let observed=self.pending.is_none()&&matches!(&self.result,Some((Panel::Providers,Ok(Review::Credentials(page)))) if page.contains_published(account,epoch));
        let exact=self.pending.is_none()&&matches!(&self.result,Some((Panel::Providers,Ok(Review::Credentials(page)))) if page.exact_publication(account,epoch));
        Some(format!("{} / {} · {}",account,epoch,if observed{
            tr(l,"Published account found on observed inventory page; login not verified","Cuenta publicada encontrada en página observada del inventario; login sin verificar")
        }else if exact{tr(l,"Exact inventory lookup did not return a matching nonrevoked subscription record","La consulta exacta no devolvió un registro de suscripción no revocado coincidente")}
        else{tr(l,"Published account not yet observed; query published account or refresh inventory","Cuenta publicada aún no observada; consulta la cuenta publicada o actualiza el inventario")}))
    }
    fn provider_auth_panel(&self,p:Panel)->bool{
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        {p==Panel::Providers&&self.provider_auth_ipc.is_some()}
        #[cfg(not(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc"))))]
        {let _=p;false}
    }
    fn provider_auth_available(&self,c:Command)->bool{
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        {
            match c{
                Command::AuthStatus=>self.provider_auth_view.can_status(),
                Command::AuthBind=>self.provider_auth_view.can_bind(),
                Command::AuthRelease=>self.provider_auth_ipc.as_ref().is_some_and(|c|self.provider_auth_view.can_release(c)),
                Command::AuthPropose(step)=>self.provider_auth_view.can_propose(step),
                Command::AuthWithdraw=>self.provider_auth_view.can_withdraw(),
                Command::AuthConfirmIntent|Command::AuthCancelReview=>self.provider_auth_view.reviewing(),
                Command::AuthPoll=>self.provider_auth_view.running(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc"))))]
        {let _=c;false}
    }
    fn provider_auth_command(&mut self,c:Command)->bool{
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        {
            let Some(config)=self.provider_auth_ipc.as_ref()else{return false;};
            match c{
                Command::AuthStatus=>self.provider_auth_view.status(config),
                Command::AuthBind=>self.provider_auth_view.bind(),
                Command::AuthRelease=>self.provider_auth_view.release(config),
                Command::AuthPropose(step)=>self.provider_auth_view.propose(config,step),
                Command::AuthWithdraw=>self.provider_auth_view.withdraw(config),
                Command::AuthConfirmIntent=>self.provider_auth_view.confirm(config),
                Command::AuthCancelReview=>self.provider_auth_view.cancel(),
                Command::AuthPoll=>self.provider_auth_view.poll(),
                _=>false,
            }
        }
        #[cfg(not(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc"))))]
        {let _=c;false}
    }
    fn has_source(&self,p:Panel)->bool{self.credentials_panel(p)||self.provider_auth_panel(p)||self.preferences_panel(p)||self.history_ipc_panel(p)||Self::local_panel(p)||self.path(p).is_some()||self.database_panel(p)||self.sessions_panel(p)||self.agent_panel(p)||self.checkpoint_panel(p)||self.download_panel(p)||self.marketplace_panel(p)}
    pub(crate) fn visible(&self,p:Panel)->bool{self.has_source(p)||self.pending.is_some()}
    fn installed(&self,id:&str)->Option<&Manifest>{self.manager.as_ref()?.installed().find(|m|m.connector==id)}
    fn selected_id(&self)->Option<&'static str>{seed(self.selected?)}
    fn advance(&mut self)->bool{if let Some(n)=self.revision.checked_add(1){self.revision=n;true}else{false}}
    pub(crate) fn navigate(&mut self,from:Panel,to:Panel){
        if from==to||!self.visible(from){return;}
        self.clear_credential_diagnostic();
        if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}
        self.result=None;self.provider_selected=None;self.schedule_selected=None;self.db_selected=None;self.db_appearance_applied=false;self.model_selected=None;self.agent_selected=None;self.agent_offset=0;self.checkpoint_events=false;self.checkpoint_offset=0;self.market_filter=0;self.market_offset=0;let _=self.advance();
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn selected_credential(&self)->Option<(&std::path::Path,&ai_ipc::product_credentials::Account)>{
        if self.pending.is_some(){return None;}
        let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return None;};
        Some((self.credentials.as_deref()?,page.navigation_row(self.provider_selected?)?))
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    pub(crate) fn retire_credential_navigation(&mut self){self.clear_credential_diagnostic();let _=self.advance();}
    fn credential_navigation_available(&self,p:Panel,c:Command)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {p==Panel::Providers&&self.selected_credential().is_some_and(|(_,r)|
            match c{Command::CredentialsOpenCodex=>r.provider=="codex",Command::CredentialsOpenClaude=>r.provider=="claude",_=>false})}
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=(p,c);false}
    }
    fn provider_count(&self)->usize{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            if let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result{return page.count();}
            if let Some((Panel::Providers,Ok(Review::ClaudeProfiles(page))))=&self.result{return page.count();}
        }
        0
    }
    fn enabled(&self,p:Panel,c:Command)->bool{
        if !self.visible(p)||self.revision==u64::MAX{return false;}
        if !self.has_source(p){return match c{
            Command::Poll=>self.pending.is_some(),
            Command::Cancel=>self.pending.as_ref().is_some_and(|p|!p.cancel.load(Ordering::Acquire)),
            _=>false,
        };}
        match c{
            Command::Read=>self.pending.is_none()&&(self.credentials_panel(p)||Self::local_panel(p)||self.path(p).is_some()),
            Command::PrefReadTheme|Command::PrefReadLanguage|Command::PrefSystem|Command::PrefLight|Command::PrefDark|Command::PrefEnglish|Command::PrefSpanish|Command::PrefClear|Command::PrefConfirm|Command::PrefCancel|Command::PrefPoll|Command::PrefApplyAppearance=>self.preferences_panel(p)&&self.pending.is_none()&&self.preference_available(c),
            Command::HistoryChatPrevious|Command::HistoryChatNext|Command::HistoryChatSelect(_)=>self.history_ipc_panel(p)&&self.history_switch_available(c),
            Command::HistoryDraftCheckpoint(..)=>self.history_ipc_panel(p)&&self.history_checkpoint_available(),
            Command::HistoryIpcAdoptGrants=>self.history_ipc_panel(p)&&self.history_catalog_available(),
            Command::AuthStatus|Command::AuthBind|Command::AuthRelease|Command::AuthPropose(_)|Command::AuthWithdraw|Command::AuthConfirmIntent|Command::AuthCancelReview|Command::AuthPoll=>self.provider_auth_panel(p)&&self.provider_auth_available(c),
            Command::HistoryIpcRead|Command::HistoryIpcNext|Command::HistoryIpcPrevious|Command::HistoryIpcRefresh|Command::HistoryIpcAfterLast|Command::HistoryIpcOpenMatch|Command::HistoryIpcReadReceipt|Command::HistoryIpcAfterReceipt|Command::HistoryIpcGrants=>self.history_ipc_panel(p)&&self.pending.is_none()&&self.history_ipc_available(c),
            Command::HistoryIpcMessagePrevious|Command::HistoryIpcMessageNext|Command::HistoryIpcBodyPrevious|Command::HistoryIpcBodyNext|Command::HistoryIpcMessageClose=>self.history_ipc_panel(p)&&self.pending.is_none()&&self.history_detail_available(c),
            Command::HistoryAdminDescribe|Command::HistoryAdminCreate(_)|Command::HistoryAdminRename(_)|Command::HistoryAdminDelete|Command::HistoryAdminConfirm|Command::HistoryAdminCancel|Command::HistoryAdminPoll=>
                self.history_ipc_panel(p)&&self.pending.is_none()&&self.history_admin_available(c),
            Command::HistoryIpcStage(_)|Command::HistoryIpcConfirmSave|Command::HistoryIpcRetrySave|Command::HistoryIpcPollSave|Command::HistoryIpcCancelReview|Command::HistoryIpcAckSave=>
                self.history_ipc_panel(p)&&self.history_save_available(c)&&(!matches!(c,Command::HistoryIpcStage(_)|Command::HistoryIpcConfirmSave|Command::HistoryIpcRetrySave|Command::HistoryIpcAckSave)||self.pending.is_none()),
            Command::MarketRead|Command::MarketAll|Command::MarketFilterA|Command::MarketFilterB|Command::MarketPrevious|Command::MarketNext=>self.marketplace_panel(p)&&self.pending.is_none()&&self.market_available(p,c),
            Command::DownloadRead|Command::DownloadNext=>self.download_panel(p)&&self.pending.is_none()&&self.download_available(c),
            Command::CheckpointRead|Command::CheckpointItems|Command::CheckpointEvents|Command::CheckpointPrevious|Command::CheckpointNext=>self.checkpoint_panel(p)&&self.pending.is_none()&&self.checkpoint_available(c),
            Command::AgentRead|Command::AgentNext|Command::AgentSelectPrevious|Command::AgentSelectNext|Command::AgentDetail|Command::AgentTaskPrevious|Command::AgentTaskNext=>self.agent_panel(p)&&self.pending.is_none()&&self.agent_available(c),
            Command::DbSessions=>self.sessions_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::BrowserPrevious|Command::BrowserNext=>p==Panel::Browser&&self.pending.is_none()&&self.browser_start(c).is_some(),
            Command::ModelTagged|Command::ModelPinned|Command::ModelNext|Command::ModelSelectPrevious|Command::ModelSelectNext|Command::ModelVerify=>self.model_panel(p)&&self.pending.is_none()&&self.model_available(c),
            Command::ScheduleNext|Command::ScheduleSelectPrevious|Command::ScheduleSelectNext|Command::ScheduleOccurrences|Command::ScheduleHistory=>self.schedule_panel(p)&&self.pending.is_none()&&self.schedule_available(c),
            Command::DbProviderAccounts|Command::DbProviderUnrevoked|Command::DbProviderDetail|Command::DbProviderParent=>p==Panel::Providers&&self.sessions_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::DbNext|Command::DbSelectPrevious|Command::DbSelectNext if p==Panel::Providers=>self.sessions_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::DbProjectChats|Command::DbProjectChatsParent|Command::DbOpenProjectChat=>p==Panel::Library&&self.database_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::DbQuestions|Command::DbPendingQuestions|Command::DbToolCalls|Command::DbPendingToolCalls|Command::DbAuthorityDetail=>p==Panel::Chat&&self.database_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::DbCatalog|Command::DbNext|Command::DbSelectPrevious|Command::DbSelectNext|Command::DbOpenChat|Command::DbWorkspaces|Command::DbOpenWorkspace|Command::DbSelectedPreferences|Command::DbGlobalPreferences|Command::DbExtensionsGlobal|Command::DbExtensionsWorkspace|Command::DbExtensionsSelected|Command::DbProjectTests|Command::DbProjectMemory|Command::DbProjectRoots|Command::DbSnapshots|Command::DbPatches|Command::DbSavedAttachments|Command::DbInstalledModels|Command::DbContextOpen|Command::DbContextLatest|Command::DbContextParent|Command::DbNodes|Command::DbDelegation|Command::DbDistributedDetail|Command::DbApplyAppearance=>self.database_panel(p)&&self.pending.is_none()&&self.db_available(p,c),
            Command::Poll=>self.pending.is_some(),
            Command::Cancel=>self.pending.as_ref().is_some_and(|p|!p.cancel.load(Ordering::Acquire))||self.result.is_some(),
            Command::Apply=>p==Panel::Studio&&self.pending.is_none()&&matches!(&self.result,Some((Panel::Studio,Ok(Review::Manifest(m)))) if self.installed(&m.connector)!=Some(m)),
            Command::CredentialsOpenCodex|Command::CredentialsOpenClaude=>self.credential_navigation_available(p,c),
            Command::ClaudeNativePrepare(_)|Command::ClaudeNativeLaunch|Command::ClaudeNativePoll|Command::ClaudeNativeCancel=>self.native_terminal_available(p,c),
            Command::CredentialsNextPage|Command::CredentialsPreviousPage|Command::CredentialsRefresh|Command::CredentialsStatus|Command::CredentialsCurrent|Command::CredentialsExact|Command::CredentialsPublished|Command::CredentialsClaudeProfiles|Command::CredentialsClaudeDiagnostic=>self.credentials_available(p,c),
            Command::ProviderPrevious=>p==Panel::Providers&&self.pending.is_none()&&self.provider_selected.is_some_and(|i|i>0&&i<self.provider_count()),
            Command::ProviderNext=>p==Panel::Providers&&self.pending.is_none()&&self.provider_count()>0&&self.provider_selected.is_none_or(|i|i.checked_add(1).is_some_and(|n|n<self.provider_count())),
            Command::Select(slot)=>p==Panel::Studio&&seed(slot).is_some()&&self.selected!=Some(slot),
            Command::Rollback=>p==Panel::Studio&&self.pending.is_none()&&self.selected_id().is_some_and(|id|self.previous.contains_key(id)&&self.installed(id).is_some()),
            Command::Remove=>p==Panel::Studio&&self.pending.is_none()&&self.selected_id().is_some_and(|id|self.installed(id).is_some()),
        }
    }
    pub(crate) fn action(&self,p:Panel,c:Command)->Option<Action>{
        self.enabled(p,c).then_some(Action::ServiceReview{panel:p,revision:self.revision,command:c})
    }
    pub(crate) fn controls(&self,p:Panel)->Vec<ControlSpec>{
        if !self.visible(p){return Vec::new();}
        let mut controls=vec![
            ("service-review-read",if Self::local_panel(p){Text::LocalResourcesRead}else if self.model_panel(p){Text::ModelCatalogRead}else if self.schedule_panel(p){Text::ScheduleRead}else if self.database_panel(p){Text::OfflineDbRead}else{Text::ServiceReviewRead},Command::Read,false),
            ("service-review-poll",Text::ServiceReviewPoll,Command::Poll,false),
            ("service-review-cancel",Text::ServiceReviewCancel,Command::Cancel,false),
        ];
        if !self.has_source(p){controls.retain(|(_,_,c,_)|matches!(c,Command::Poll|Command::Cancel));}
        if self.provider_auth_panel(p){
            controls.extend([("service-auth-status",Text::AuthStatus,Command::AuthStatus,false),
                ("service-auth-bind",Text::AuthBind,Command::AuthBind,false),
                ("service-auth-release",Text::AuthRelease,Command::AuthRelease,false),
                ("service-auth-initialize",Text::AuthInitialize,Command::AuthPropose(1),false),
                ("service-auth-check-account",Text::AuthCheckAccount,Command::AuthPropose(2),false),
                ("service-auth-start-login",Text::AuthStartLogin,Command::AuthPropose(3),false),
                ("service-auth-open-browser",Text::AuthOpenBrowser,Command::AuthPropose(4),false),
                ("service-auth-native-poll",Text::AuthNativePoll,Command::AuthPropose(5),false),
                ("service-auth-native-cancel",Text::AuthNativeCancel,Command::AuthPropose(6),false),
                ("service-auth-finish-native",Text::AuthFinishNative,Command::AuthPropose(7),false),
                ("service-auth-publish",Text::AuthPublish,Command::AuthPropose(8),false),
                ("service-auth-abort",Text::AuthAbort,Command::AuthPropose(9),false),
                ("service-auth-withdraw",Text::AuthWithdraw,Command::AuthWithdraw,false),
                ("service-auth-confirm",Text::AuthConfirmIntent,Command::AuthConfirmIntent,false),
                ("service-auth-cancel-review",Text::AuthCancelReview,Command::AuthCancelReview,false),
                ("service-auth-poll",Text::AuthPoll,Command::AuthPoll,false)]);
            if self.path(p).is_none()&&!self.database_panel(p)&&!self.credentials_panel(p){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if self.credentials_panel(p){
            controls.extend([
                ("credential-status",Text::CredentialStatus,Command::CredentialsStatus,false),
                ("credential-current",Text::CredentialCurrent,Command::CredentialsCurrent,false),
                ("credential-exact",Text::CredentialExact,Command::CredentialsExact,false),
                ("credential-published",Text::CredentialPublished,Command::CredentialsPublished,false),
                ("credential-claude-profiles",Text::CredentialClaudeProfiles,Command::CredentialsClaudeProfiles,false),
                ("credential-claude-diagnostic",Text::CredentialClaudeDiagnostic,Command::CredentialsClaudeDiagnostic,false),
                ("credential-refresh",Text::CredentialRefresh,Command::CredentialsRefresh,false),
                ("credential-previous-page",Text::CredentialPreviousPage,Command::CredentialsPreviousPage,false),
                ("credential-next-page",Text::CredentialNextPage,Command::CredentialsNextPage,false),
                ("credential-previous-account",Text::CredentialPreviousAccount,Command::ProviderPrevious,false),
                ("credential-next-account",Text::CredentialNextAccount,Command::ProviderNext,false),
            ]);
        }
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.credentials_panel(p)&&self.claude_native_terminal.configured(){
            controls.extend([
                ("claude-native-create",Text::ClaudeNativeCreate,Command::ClaudeNativePrepare(1),false),
                ("claude-native-status",Text::ClaudeNativeAuthStatus,Command::ClaudeNativePrepare(12),false),
                ("claude-native-login",Text::ClaudeNativeLogin,Command::ClaudeNativePrepare(2),false),
                ("claude-native-logout",Text::ClaudeNativeLogout,Command::ClaudeNativePrepare(3),false),
                ("claude-native-open",Text::ClaudeNativeOpen,Command::ClaudeNativePrepare(4),false),
                ("claude-native-resume",Text::ClaudeNativeResume,Command::ClaudeNativePrepare(5),false),
                ("claude-native-diagnose",Text::ClaudeNativeDiagnose,Command::ClaudeNativePrepare(6),false),
                ("claude-native-forget",Text::ClaudeNativeForget,Command::ClaudeNativePrepare(7),false),
                ("claude-native-release",Text::ClaudeNativeRelease,Command::ClaudeNativePrepare(8),false),
                ("claude-native-inventory",Text::ClaudeNativeInventory,Command::ClaudeNativePrepare(9),false),
                ("claude-native-revoke",Text::ClaudeNativeRevoke,Command::ClaudeNativePrepare(10),false),
                ("claude-native-reconcile",Text::ClaudeNativeReconcile,Command::ClaudeNativePrepare(11),false),
                ("claude-native-launch",Text::ClaudeNativeLaunch,Command::ClaudeNativeLaunch,false),
                ("claude-native-poll",Text::ClaudeNativePoll,Command::ClaudeNativePoll,false),
                ("claude-native-cancel",Text::ClaudeNativeCancel,Command::ClaudeNativeCancel,false),
            ]);
        }
        if self.preferences_panel(p){
            controls.extend([("service-pref-read-theme",Text::PrefReadTheme,Command::PrefReadTheme,false),
                ("service-pref-read-language",Text::PrefReadLanguage,Command::PrefReadLanguage,false),
                ("service-pref-system",Text::PrefSystem,Command::PrefSystem,false),
                ("service-pref-light",Text::PrefLight,Command::PrefLight,false),
                ("service-pref-dark",Text::PrefDark,Command::PrefDark,false),
                ("service-pref-english",Text::PrefEnglish,Command::PrefEnglish,false),
                ("service-pref-spanish",Text::PrefSpanish,Command::PrefSpanish,false),
                ("service-pref-clear",Text::PrefClear,Command::PrefClear,false),
                ("service-pref-confirm",Text::PrefConfirm,Command::PrefConfirm,false),
                ("service-pref-cancel",Text::PrefCancel,Command::PrefCancel,false),
                ("service-pref-poll",Text::PrefPoll,Command::PrefPoll,false),
                ("service-pref-apply",Text::PrefApplyAppearance,Command::PrefApplyAppearance,false)]);
            if self.path(p).is_none()&&!self.database_panel(p){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if self.history_ipc_panel(p){
            controls.extend([("service-history-ipc-read",Text::HistoryIpcRead,Command::HistoryIpcRead,false),("service-history-ipc-next",Text::HistoryIpcNext,Command::HistoryIpcNext,false),
                ("service-history-ipc-previous",Text::HistoryIpcPrevious,Command::HistoryIpcPrevious,false),
                ("service-history-ipc-refresh",Text::HistoryIpcRefresh,Command::HistoryIpcRefresh,false),
                ("service-history-ipc-after-last",Text::HistoryIpcAfterLast,Command::HistoryIpcAfterLast,false),
                ("service-history-ipc-open-match",Text::HistoryIpcOpenMatch,Command::HistoryIpcOpenMatch,false),
                ("service-history-message-prev",Text::HistoryIpcMessagePrevious,Command::HistoryIpcMessagePrevious,false),
                ("service-history-message-next",Text::HistoryIpcMessageNext,Command::HistoryIpcMessageNext,false),
                ("service-history-body-prev",Text::HistoryIpcBodyPrevious,Command::HistoryIpcBodyPrevious,false),
                ("service-history-body-next",Text::HistoryIpcBodyNext,Command::HistoryIpcBodyNext,false),
                ("service-history-message-close",Text::HistoryIpcMessageClose,Command::HistoryIpcMessageClose,false),
                ("service-history-save-confirm",Text::HistoryIpcConfirmSave,Command::HistoryIpcConfirmSave,false),
                ("service-history-save-retry",Text::HistoryIpcRetrySave,Command::HistoryIpcRetrySave,false),
                ("service-history-save-poll",Text::HistoryIpcPollSave,Command::HistoryIpcPollSave,false),
                ("service-history-save-cancel",Text::HistoryIpcCancelReview,Command::HistoryIpcCancelReview,false),
                ("service-history-grants",Text::HistoryIpcGrants,Command::HistoryIpcGrants,false),
                ("service-history-receipt-read",Text::HistoryIpcReadReceipt,Command::HistoryIpcReadReceipt,false),
                ("service-history-after-receipt",Text::HistoryIpcAfterReceipt,Command::HistoryIpcAfterReceipt,false),
                ("service-history-save-ack",Text::HistoryIpcAckSave,Command::HistoryIpcAckSave,false),
                ("service-history-admin-describe",Text::HistoryAdminDescribe,Command::HistoryAdminDescribe,false),
                ("service-history-admin-delete",Text::HistoryAdminDelete,Command::HistoryAdminDelete,false),
                ("service-history-admin-confirm",Text::HistoryAdminConfirm,Command::HistoryAdminConfirm,false),
                ("service-history-admin-cancel",Text::HistoryAdminCancel,Command::HistoryAdminCancel,false),
                ("service-history-admin-poll",Text::HistoryAdminPoll,Command::HistoryAdminPoll,false)]);
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if self.marketplace_panel(p){
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
            controls.extend([
                ("service-market-read",Text::MarketCacheRead,Command::MarketRead,false),
                ("service-market-all",Text::MarketAll,Command::MarketAll,self.market_filter==0),
                ("service-market-filter-a",if p==Panel::Studio{Text::MarketRemote}else{Text::MarketVision},Command::MarketFilterA,self.market_filter==1),
                ("service-market-filter-b",if p==Panel::Studio{Text::MarketReadOnly}else{Text::MarketTools},Command::MarketFilterB,self.market_filter==2),
                ("service-market-previous",Text::MarketPrevious,Command::MarketPrevious,false),
                ("service-market-next",Text::MarketNext,Command::MarketNext,false),
            ]);
        }
        if self.download_panel(p){
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
            controls.extend([
                ("service-download-read",Text::DownloadQueueRead,Command::DownloadRead,false),
                ("service-download-next",Text::DownloadQueueNext,Command::DownloadNext,false),
            ]);
        }
        if self.checkpoint_panel(p){
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
            controls.extend([
                ("service-checkpoint-read",Text::ContextCheckpointRead,Command::CheckpointRead,false),
                ("service-checkpoint-items",Text::ContextCheckpointItems,Command::CheckpointItems,!self.checkpoint_events),
                ("service-checkpoint-events",Text::ContextCheckpointEvents,Command::CheckpointEvents,self.checkpoint_events),
                ("service-checkpoint-previous",Text::ContextCheckpointPrevious,Command::CheckpointPrevious,false),
                ("service-checkpoint-next",Text::ContextCheckpointNext,Command::CheckpointNext,false),
            ]);
        }
        if self.agent_panel(p){
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
            controls.extend([
                ("service-agent-read",Text::AgentStatusRead,Command::AgentRead,false),
                ("service-agent-next",Text::AgentStatusNext,Command::AgentNext,false),
                ("service-agent-select-previous",Text::AgentStatusSelectPrevious,Command::AgentSelectPrevious,false),
                ("service-agent-select-next",Text::AgentStatusSelectNext,Command::AgentSelectNext,false),
                ("service-agent-detail",Text::AgentStatusDetail,Command::AgentDetail,false),
                ("service-agent-task-previous",Text::AgentStatusTaskPrevious,Command::AgentTaskPrevious,false),
                ("service-agent-task-next",Text::AgentStatusTaskNext,Command::AgentTaskNext,false),
            ]);
        }
        if self.model_panel(p){controls.extend([
            ("service-model-tagged",Text::ModelCatalogTagged,Command::ModelTagged,false),
            ("service-model-pinned",Text::ModelCatalogPinned,Command::ModelPinned,false),
            ("service-model-next",Text::ModelCatalogNext,Command::ModelNext,false),
            ("service-model-select-previous",Text::ModelCatalogSelectPrevious,Command::ModelSelectPrevious,false),
            ("service-model-select-next",Text::ModelCatalogSelectNext,Command::ModelSelectNext,false),
            ("service-model-verify",Text::ModelCatalogVerify,Command::ModelVerify,false),
        ]);}
        if p==Panel::Browser&&self.browser.is_some(){controls.extend([
            ("service-browser-previous",Text::BrowserSourcePrevious,Command::BrowserPrevious,false),
            ("service-browser-next",Text::BrowserSourceNext,Command::BrowserNext,false),
        ]);}
        if self.schedule_panel(p){controls.extend([
            ("service-schedule-next",Text::Next,Command::ScheduleNext,false),
            ("service-schedule-select-previous",Text::ScheduleSelectPrevious,Command::ScheduleSelectPrevious,false),
            ("service-schedule-select-next",Text::ScheduleSelectNext,Command::ScheduleSelectNext,false),
            ("service-schedule-occurrences",Text::ScheduleOccurrences,Command::ScheduleOccurrences,false),
            ("service-schedule-history",Text::ScheduleHistory,Command::ScheduleHistory,false),
        ]);}
        if p==Panel::Cluster&&self.database_panel(p){
            controls.extend([
                ("service-db-nodes",Text::DbNodes,Command::DbNodes,false),
                ("service-db-next",Text::DbNext,Command::DbNext,false),
                ("service-db-select-previous",Text::DbSelectPreviousItem,Command::DbSelectPrevious,false),
                ("service-db-select-next",Text::DbSelectNextItem,Command::DbSelectNext,false),
                ("service-db-distributed-detail",Text::DbDistributedDetail,Command::DbDistributedDetail,false),
            ]);
            if !Self::local_panel(p){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if p==Panel::Agents&&self.database_panel(p){
            controls.extend([
                ("service-db-delegation",Text::DbDelegation,Command::DbDelegation,false),
                ("service-db-next",Text::DbNext,Command::DbNext,false),
                ("service-db-select-previous",Text::DbSelectPreviousItem,Command::DbSelectPrevious,false),
                ("service-db-select-next",Text::DbSelectNextItem,Command::DbSelectNext,false),
                ("service-db-distributed-detail",Text::DbDistributedDetail,Command::DbDistributedDetail,false),
            ]);
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if p==Panel::Chat&&self.database_panel(p){controls.extend([
            ("service-db-catalog",Text::DbCatalog,Command::DbCatalog,false),
            ("service-db-next",Text::DbNext,Command::DbNext,false),
            ("service-db-select-previous",Text::DbSelectPrevious,Command::DbSelectPrevious,false),
            ("service-db-select-next",Text::DbSelectNext,Command::DbSelectNext,false),
            ("service-db-open-chat",Text::DbOpenChat,Command::DbOpenChat,false),
            ("service-db-questions",Text::DbQuestions,Command::DbQuestions,false),
            ("service-db-pending-questions",Text::DbPendingQuestions,Command::DbPendingQuestions,false),
            ("service-db-tool-calls",Text::DbToolCalls,Command::DbToolCalls,false),
            ("service-db-pending-tool-calls",Text::DbPendingToolCalls,Command::DbPendingToolCalls,false),
            ("service-db-authority-detail",Text::DbAuthorityDetail,Command::DbAuthorityDetail,false),
            ("service-db-delegation",Text::DbDelegation,Command::DbDelegation,false),
            ("service-db-distributed-detail",Text::DbDistributedDetail,Command::DbDistributedDetail,false),
        ]);}
        if p==Panel::Library&&self.database_panel(p){controls.extend([
            ("service-db-workspaces",Text::DbWorkspaces,Command::DbWorkspaces,false),
            ("service-db-next",Text::DbNext,Command::DbNext,false),
            ("service-db-select-previous",Text::DbSelectPreviousItem,Command::DbSelectPrevious,false),
            ("service-db-select-next",Text::DbSelectNextItem,Command::DbSelectNext,false),
            ("service-db-open-workspace",Text::DbOpenWorkspace,Command::DbOpenWorkspace,false),
            ("service-db-project-chats",Text::DbProjectChats,Command::DbProjectChats,false),
            ("service-db-project-chats-parent",Text::DbProjectChatsParent,Command::DbProjectChatsParent,false),
            ("service-db-open-project-chat",Text::DbOpenProjectChat,Command::DbOpenProjectChat,false),
            ("service-db-selected-preferences",Text::DbSelectedPreferences,Command::DbSelectedPreferences,false),
            ("service-db-extensions-selected",Text::DbExtensionsSelected,Command::DbExtensionsSelected,false),
            ("service-db-project-tests",Text::DbProjectTests,Command::DbProjectTests,false),
            ("service-db-project-memory",Text::DbProjectMemory,Command::DbProjectMemory,false),
            ("service-db-project-roots",Text::DbProjectRoots,Command::DbProjectRoots,false),
            ("service-db-snapshots",Text::DbSnapshots,Command::DbSnapshots,false),
            ("service-db-patches",Text::DbPatches,Command::DbPatches,false),
            ("service-db-saved-attachments",Text::DbSavedAttachments,Command::DbSavedAttachments,false),
            ("service-db-installed-models",Text::DbInstalledModels,Command::DbInstalledModels,false),
        ]);}
        if p==Panel::Context&&self.database_panel(p){
            controls.extend([
                ("service-db-context-open",Text::DbContextOpen,Command::DbContextOpen,false),
                ("service-db-context-latest",Text::DbContextLatest,Command::DbContextLatest,false),
                ("service-db-context-parent",Text::DbContextParent,Command::DbContextParent,false),
                ("service-db-next",Text::DbNext,Command::DbNext,false),
                ("service-db-select-previous",Text::DbSelectPreviousItem,Command::DbSelectPrevious,false),
                ("service-db-select-next",Text::DbSelectNextItem,Command::DbSelectNext,false),
            ]);
            if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
        }
        if self.sessions_panel(p){
            controls.push(("service-db-sessions",Text::DbSessions,Command::DbSessions,false));
            if p==Panel::Providers{
                controls.extend([
                    ("service-db-next",Text::DbNext,Command::DbNext,false),
                    ("service-db-select-previous",Text::DbSelectPreviousItem,Command::DbSelectPrevious,false),
                    ("service-db-select-next",Text::DbSelectNextItem,Command::DbSelectNext,false),
                    ("service-db-provider-accounts",Text::DbProviderAccounts,Command::DbProviderAccounts,false),
                    ("service-db-provider-unrevoked",Text::DbProviderUnrevoked,Command::DbProviderUnrevoked,false),
                    ("service-db-provider-detail",Text::DbProviderDetail,Command::DbProviderDetail,false),
                    ("service-db-provider-parent",Text::DbProviderParent,Command::DbProviderParent,false),
                ]);
                if self.path(p).is_none(){controls.retain(|(_,_,c,_)|*c!=Command::Read);}
            }
        }
        if p==Panel::Settings&&self.database_panel(p){controls.extend([
            ("service-db-global-preferences",Text::DbGlobalPreferences,Command::DbGlobalPreferences,false),
            ("service-db-extensions-global",Text::DbExtensionsGlobal,Command::DbExtensionsGlobal,false),
            ("service-db-extensions-workspace",Text::DbExtensionsWorkspace,Command::DbExtensionsWorkspace,false),
            ("service-db-next",Text::DbNext,Command::DbNext,false),
        ]);}
        if matches!(p,Panel::Settings|Panel::Library)&&self.database_panel(p){
            controls.push(("service-db-apply-appearance",Text::DbApplyAppearance,Command::DbApplyAppearance,self.db_appearance_applied));
        }
        if p==Panel::Studio&&self.path(p).is_some(){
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
    fn read(&mut self,p:Panel,command:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.credentials_panel(p){return self.credentials_send(crate::product_credentials_view::first(),Vec::new());}
        let path=self.path(p).cloned();
        if !self.has_source(p){return None;}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        let history_ipc=if self.history_ipc_panel(p)&&matches!(command,Command::HistoryIpcRead|Command::HistoryIpcNext|Command::HistoryIpcPrevious|Command::HistoryIpcRefresh|Command::HistoryIpcAfterLast|Command::HistoryIpcOpenMatch){Some((self.history_ipc.clone()?,self.history_ipc_cursor(command)?))}else{None};
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        let receipt=if self.history_ipc_panel(p)&&matches!(command,Command::HistoryIpcReadReceipt|Command::HistoryIpcAfterReceipt){Some((self.history_ipc.clone()?,self.history_outbox.receipt_read()?))}else{None};
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        let grants=if self.history_ipc_panel(p)&&command==Command::HistoryIpcGrants{self.history_catalog_observation=None;self.history_ipc.clone()}else{None};
        #[cfg(all(target_os="linux",feature="context-checkpoint"))]
        let checkpoint=if self.checkpoint_panel(p)&&command==Command::CheckpointRead{self.context_checkpoint.clone()}else{None};
        #[cfg(all(target_os="linux",feature="agent-status"))]
        let agent_query=if self.agent_panel(p)&&matches!(command,Command::AgentRead|Command::AgentNext|Command::AgentDetail){Some((self.agent_status.clone()?,self.agent_query(command)?))}else{None};
        #[cfg(all(target_os="linux",feature="marketplace-cache"))]
        let market=if self.marketplace_panel(p)&&command==Command::MarketRead{self.marketplace.clone()}else{None};
        #[cfg(all(target_os="linux",feature="download-review"))]
        let download_query=if self.download_panel(p)&&matches!(command,Command::DownloadRead|Command::DownloadNext){Some((self.downloads.clone()?,self.download_query(command)?))}else{None};
        let model_query=if self.model_panel(p)&&matches!(command,Command::Read|Command::ModelTagged|Command::ModelPinned|Command::ModelNext|Command::ModelVerify){Some(self.model_query(command)?)}else{None};
        let browser_review=if p==Panel::Browser{Some((self.browser.clone()?,self.browser_start(command)?))}else{None};
        #[cfg(all(target_os="linux",feature="project-scheduler"))]
        let schedule=self.schedule.as_ref().filter(|_|p==Panel::Jobs).cloned();
        #[cfg(all(target_os="linux",feature="project-scheduler"))]
        let query=if schedule.is_some(){Some(self.schedule_query(command)?)}else{None};
        #[cfg(all(target_os="linux",feature="offline-db"))]
        let db_request=self.db_request(p,command).and_then(|r|Some((self.db.as_ref()?.path().clone(),r)));
        let _=command;self.result=None;self.schedule_selected=None;self.db_selected=None;self.db_appearance_applied=false;self.model_selected=None;self.agent_selected=None;self.agent_offset=0;self.checkpoint_events=false;self.checkpoint_offset=0;self.market_filter=0;self.market_offset=0;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-service-review".into()).spawn(move||{
            let result=(||{
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                if let Some((config,query))=history_ipc{return config.run_page(query,&flag).map(Review::HistoryIpc);}
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                if let Some((config,receipt))=receipt{return if command==Command::HistoryIpcAfterReceipt{
                    config.run_after_receipt(receipt,&flag).map(Review::HistoryIpc)
                }else{config.run_receipt(receipt,&flag).map(Review::HistoryIpc)};}
                #[cfg(all(target_os="linux",feature="history-ipc"))]
                if let Some(config)=grants{return config.discover(&flag).map(Review::HistoryGrants);}
                #[cfg(feature="local-resources")]
                if Self::local_panel(p)&&command==Command::Read{return crate::local_resources::run(&flag).map(Review::Resources);}
                if let Some((config,start))=browser_review{return config.run(start,&flag).map(Review::Browser);}
                #[cfg(all(target_os="linux",feature="project-scheduler"))]
                if let (Some(config),Some(query))=(schedule,query){return crate::schedule_review::run(config,query,&flag).map(Review::Schedule);}
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if let Some((directory,request))=db_request{return crate::db_review::run(&directory,request,&flag).map(Review::Database);}
                #[cfg(all(target_os="linux",feature="agent-status"))]
                if let Some((config,query))=agent_query{return crate::agent_status::run(config,query,&flag).map(Review::AgentStatus);}
                #[cfg(all(target_os="linux",feature="context-checkpoint"))]
                if let Some(config)=checkpoint{return crate::context_checkpoint::run(config,&flag).map(Review::ContextCheckpoint);}
                #[cfg(all(target_os="linux",feature="download-review"))]
                if let Some((config,query))=download_query{return crate::download_review::run(config,query,&flag).map(Review::Downloads);}
                #[cfg(all(target_os="linux",feature="marketplace-cache"))]
                if let Some(config)=market{return crate::marketplace_review::run(config,p,&flag).map(Review::Marketplace);}
                let path=path.ok_or(Failure::Invalid)?;
                if let Some(query)=model_query{return crate::model_catalog_review::run(&path,query,&flag).map(Review::ModelCatalog);}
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
        self.poll_armed=None;self.pending=Some(Pending{panel:p,cancel,rx});None
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn credentials_send(&mut self,request:ai_ipc::product_credentials::Request,previous:Vec<ai_ipc::product_credentials::Request>)->Option<Notice>{
        let dir=self.credentials.clone()?;self.clear_credential_diagnostic();self.result=None;self.provider_selected=None;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-credential-inventory".into()).spawn(move||{
            let _=tx.send(crate::product_credentials_view::run(&dir,request,previous,&flag).map(Review::Credentials));
        });
        if worker.is_err(){self.result=Some((Panel::Providers,Err(Failure::Io)));return Some(Notice::Failed);}
        self.poll_armed=None;self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});None
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    fn native_profiles_send(&mut self,after:String,previous:Vec<String>)->Option<Notice>{
        let dir=self.credentials.clone()?;self.clear_credential_diagnostic();self.result=None;self.provider_selected=None;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-claude-profiles".into()).spawn(move||{
            let _=tx.send(crate::product_credentials_view::read_claude_profiles(&dir,after,previous,&flag).map(Review::ClaudeProfiles));
        });
        if worker.is_err(){self.result=Some((Panel::Providers,Err(Failure::Io)));return Some(Notice::Failed);}
        self.poll_armed=None;self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});None
    }
    fn native_terminal_command(&mut self,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            use crate::claude_native_terminal::{self as native,Operation};
            match c{
                Command::ClaudeNativePrepare(code)=>{
                    let operation=Operation::from_code(code)?;
                    let profile=self.native_terminal_profile(operation)?.to_owned();
                    let config=self.claude_native_terminal.config()?;
                    let dir=self.credentials.clone()?;
                    self.clear_credential_diagnostic();
                    let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
                    let(tx,rx)=mpsc::sync_channel(1);
                    let worker=std::thread::Builder::new().name("rust-ai-claude-native-review".into()).spawn(move||{
                        let result=native::prepare(config,dir,operation,profile,&flag);
                        let _=tx.send(Ok(Review::ClaudeNativePrepared(result)));
                    });
                    if worker.is_err(){return Some(Notice::Failed);}
                    self.native_prepare_pending=true;self.poll_armed=None;
                    self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});None
                }
                Command::ClaudeNativeLaunch=>{
                    let launched=self.claude_native_terminal.launch();
                    self.retire_native_inventory();self.poll_armed=None;
                    (!launched).then_some(Notice::Failed)
                }
                Command::ClaudeNativePoll=>{let _=self.collect_native_terminal();None}
                Command::ClaudeNativeCancel=>{self.claude_native_terminal.clear_review();None}
                _=>Some(Notice::Failed),
            }
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=c;Some(Notice::Failed)}
    }
    fn credentials_page(&mut self,c:Command)->Option<Notice>{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            if c==Command::CredentialsStatus{return self.credentials_send(crate::product_credentials_view::status(),Vec::new());}
            if c==Command::CredentialsCurrent{return self.credentials_send(crate::product_credentials_view::current(),Vec::new());}
            if c==Command::CredentialsClaudeProfiles{return self.native_profiles_send(String::new(),vec![]);}
            if matches!(c,Command::CredentialsNextPage|Command::CredentialsPreviousPage|Command::CredentialsRefresh){
                if let Some((Panel::Providers,Ok(Review::ClaudeProfiles(page))))=&self.result{
                    let query=match c{
                        Command::CredentialsNextPage=>page.next_page(),
                        Command::CredentialsPreviousPage=>page.previous_page(),
                        _=>Some(page.refresh()),
                    };
                    let Some((after,previous))=query else{return Some(Notice::Failed);};
                    return self.native_profiles_send(after,previous);
                }
            }
            if c==Command::CredentialsClaudeDiagnostic{
                let dir=self.credentials.clone()?;let profile=self.diagnostic_target()?.to_owned();
                self.clear_credential_diagnostic();self.poll_armed=None;
                let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);
                let(tx,rx)=mpsc::sync_channel(1);
                let worker=std::thread::Builder::new().name("rust-ai-claude-diagnostic".into()).spawn(move||{
                    let result=crate::product_credentials_view::run_diagnostic(&dir,profile.clone(),&flag);
                    let _=tx.send(Ok(Review::ClaudeDiagnostic{profile,result}));
                });
                if worker.is_err(){return Some(Notice::Failed);}
                self.credential_diagnostic_pending=true;
                self.pending=Some(Pending{panel:Panel::Providers,cancel,rx});return None;
            }
            if c==Command::CredentialsPublished{
                let Some(request)=self.published_lookup()else{return Some(Notice::Failed);};
                return self.credentials_send(request,Vec::new());
            }
            let Some((Panel::Providers,Ok(Review::Credentials(page))))=&self.result else{return Some(Notice::Failed);};
            let query=match c{
                Command::CredentialsNextPage=>page.next_page(),
                Command::CredentialsPreviousPage=>page.previous_page(),
                Command::CredentialsRefresh=>Some(page.refresh()),
                Command::CredentialsExact=>self.provider_selected.and_then(|i|page.exact_selected(i)),
                _=>None,
            };
            let Some((request,previous))=query else{return Some(Notice::Failed);};
            self.credentials_send(request,previous)
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {let _=c;Some(Notice::Failed)}
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    fn invalidate_active_history(&mut self){
        if self.result.as_ref().is_some_and(|(panel,_)|*panel==Panel::Chat){self.result=None;}
        if let Some(p)=self.pending.as_ref().filter(|p|p.panel==Panel::Chat){p.cancel.store(true,Ordering::Release);}
    }
    fn receipt_running(&self)->bool{
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.claude_native_terminal.pending(){return true;}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {self.history_outbox.running()||self.history_admin.running()||self.preferences_view.running()
            ||self.parked_history_outboxes.values().any(|o|o.running())}
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {false}
    }
    fn collect_receipts(&mut self)->bool{
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        {
            // Each receiver belongs to its original immutable request. Only
            // active-chat completions may invalidate the active history.
            let active=self.history_save_command(Command::HistoryIpcPollSave);
            let admin=self.history_admin_command(Command::HistoryAdminPoll);
            let preference=self.preference_command(Command::PrefPoll);
            let mut parked=false;
            for outbox in self.parked_history_outboxes.values_mut(){parked|=outbox.poll();}
            active||admin||preference||parked
        }
        #[cfg(not(all(target_os="linux",feature="history-ipc")))]
        {false}
    }
    /// Collect existing workers only; no request is started here.
    /// Each timer has a unique ticket even when channels are still empty.
    pub(crate) fn read_poll_delay(&self)->Option<std::time::Duration>{
        if self.pending.is_some()||self.receipt_running(){return Some(std::time::Duration::from_millis(150));}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            let diagnostic=self.credential_diagnostic.as_ref().and_then(|d|d.remaining());
            let review=self.claude_native_terminal.review_remaining();
            return match (diagnostic,review){
                (Some(a),Some(b))=>Some(a.min(b)),
                (a,b)=>a.or(b),
            };
        }
        #[cfg(not(all(target_os="linux",feature="diagnostic-ipc")))]
        {None}
    }
    pub(crate) fn arm_read_poll(&mut self)->Option<u64>{
        if self.read_poll_delay().is_none()||self.poll_armed.is_some()||self.revision==u64::MAX{return None;}
        self.poll_ticket=self.poll_ticket.checked_add(1)?;
        self.poll_armed=Some(self.poll_ticket);Some(self.poll_ticket)
    }
    pub(crate) fn wake_read_poll(&mut self,p:Panel,ticket:u64)->(bool,Option<Notice>){
        if self.poll_armed!=Some(ticket){return (false,None);}
        self.poll_armed=None;
        if self.revision==u64::MAX{return (false,None);}
        let mut changed=self.collect_receipts();
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        {
            changed|=self.collect_native_terminal();
            changed|=self.claude_native_terminal.expire_review();
        }
        let notice=if self.pending.is_some(){
            let notice=self.poll(p);
            changed|=self.pending.is_none();notice
        }else{None};
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if let Some(d)=&mut self.credential_diagnostic{changed|=d.expire();}
        // Empty channel observations do not retire controls or selections.
        if changed{(self.advance(),notice)}else{(false,None)}
    }
    fn poll(&mut self,p:Panel)->Option<Notice>{
        let pending=self.pending.as_ref()?;
        let result=match pending.rx.try_recv(){Err(TryRecvError::Empty)=>return None,Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        let origin=pending.panel;
        let discard=pending.cancel.load(Ordering::Acquire)||p!=origin;
        self.pending=None;self.poll_armed=None;
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        let was_diagnostic=std::mem::take(&mut self.credential_diagnostic_pending);
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        let was_native_prepare=std::mem::take(&mut self.native_prepare_pending);
        if discard{return None;}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        let result=match result{
            Ok(Review::ClaudeNativePrepared(result))=>{
                match result{
                    Ok(review) if was_native_prepare&&self.native_terminal_profile(review.operation())==Some(review.profile())=>{
                        self.claude_native_terminal.receive(review);return None;
                    }
                    _=>{self.claude_native_terminal.clear_review();return Some(Notice::Failed);}
                }
            }
            Err(_) if was_native_prepare=>return Some(Notice::Failed),
            Ok(Review::ClaudeDiagnostic{profile,result})=>{
                self.clear_credential_diagnostic();
                if !was_diagnostic||self.diagnostic_target()!=Some(profile.as_str()){return None;}
                match result{
                    Ok(d) if d.profile()==profile&&d.current()=>{self.credential_diagnostic=Some(d);return None;}
                    _=>return Some(Notice::Failed),
                }
            }
            Err(_) if was_diagnostic=>return Some(Notice::Failed),
            other=>other,
        };
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if let Ok(Review::HistoryGrants(grants))=&result{self.history_catalog_observation=Some(grants.clone());}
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
    pub(crate) fn take_project_chat(&mut self,p:Panel,revision:u64)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if self.action(p,Command::DbOpenProjectChat)!=Some(Action::ServiceReview{panel:p,revision,command:Command::DbOpenProjectChat}){return false;}
            let Some(chat)=self.db_snapshot(p).and_then(|s|crate::db_review::project_chat_at(s,self.db_selected?)).cloned()else{return false;};
            if !self.advance(){return false;}
            let Some(config)=self.db.as_mut()else{return false;};config.select_chat(chat);true
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {let _=(p,revision);false}
    }
    pub(crate) fn apply(&mut self,p:Panel,revision:u64,c:Command)->(bool,Option<Notice>){
        if matches!(c,Command::CredentialsOpenCodex|Command::CredentialsOpenClaude|Command::PrefApplyAppearance|Command::DbApplyAppearance|Command::DbOpenProjectChat|Command::HistoryIpcStage(_)|Command::HistoryAdminCreate(_)|Command::HistoryAdminRename(_)|Command::HistoryChatPrevious|Command::HistoryChatNext|Command::HistoryChatSelect(_)|Command::HistoryDraftCheckpoint(..)|Command::HistoryIpcAdoptGrants)||self.action(p,c)!=Some(Action::ServiceReview{panel:p,revision,command:c})||!self.advance(){return (false,None);}
        let notice=match c{
            Command::AuthStatus|Command::AuthBind|Command::AuthRelease|Command::AuthPropose(_)|Command::AuthWithdraw|Command::AuthConfirmIntent|Command::AuthCancelReview|Command::AuthPoll=>return (self.provider_auth_command(c),None),
            Command::PrefReadTheme|Command::PrefReadLanguage|Command::PrefSystem|Command::PrefLight|Command::PrefDark|Command::PrefEnglish|Command::PrefSpanish|Command::PrefClear|Command::PrefConfirm|Command::PrefCancel|Command::PrefPoll=>return (self.preference_command(c),None),
            Command::HistoryIpcMessagePrevious|Command::HistoryIpcMessageNext|Command::HistoryIpcBodyPrevious|Command::HistoryIpcBodyNext|Command::HistoryIpcMessageClose=>return (self.history_detail_command(c),None),
            Command::HistoryIpcConfirmSave|Command::HistoryIpcRetrySave|Command::HistoryIpcPollSave|Command::HistoryIpcCancelReview|Command::HistoryIpcAckSave=>return (self.history_save_command(c),None),
            Command::HistoryIpcStage(_)|Command::HistoryAdminCreate(_)|Command::HistoryAdminRename(_)|Command::HistoryChatPrevious|Command::HistoryChatNext|Command::HistoryChatSelect(_)|Command::HistoryDraftCheckpoint(..)|Command::HistoryIpcAdoptGrants=>return (false,None),
            Command::HistoryAdminDescribe|Command::HistoryAdminDelete|Command::HistoryAdminConfirm|Command::HistoryAdminCancel|Command::HistoryAdminPoll=>return (self.history_admin_command(c),None),
            Command::HistoryIpcRead|Command::HistoryIpcNext|Command::HistoryIpcPrevious|Command::HistoryIpcRefresh|Command::HistoryIpcAfterLast|Command::HistoryIpcOpenMatch|Command::HistoryIpcReadReceipt|Command::HistoryIpcAfterReceipt|Command::HistoryIpcGrants|Command::Read|Command::ScheduleNext|Command::ScheduleOccurrences|Command::ScheduleHistory|Command::DbCatalog|Command::DbNext|Command::DbOpenChat|Command::DbWorkspaces|Command::DbOpenWorkspace|Command::DbSelectedPreferences|Command::DbGlobalPreferences|Command::DbExtensionsGlobal|Command::DbExtensionsWorkspace|Command::DbExtensionsSelected|Command::DbProjectTests|Command::DbProjectMemory|Command::DbProjectRoots|Command::DbSnapshots|Command::DbPatches|Command::DbSavedAttachments|Command::DbInstalledModels|Command::DbContextOpen|Command::DbContextLatest|Command::DbContextParent|Command::DbNodes|Command::DbDelegation|Command::DbDistributedDetail|Command::DbSessions|Command::DbQuestions|Command::DbPendingQuestions|Command::DbToolCalls|Command::DbPendingToolCalls|Command::DbAuthorityDetail|Command::DbProviderAccounts|Command::DbProviderUnrevoked|Command::DbProviderDetail|Command::DbProviderParent|Command::DbProjectChats|Command::DbProjectChatsParent|Command::BrowserPrevious|Command::BrowserNext|Command::ModelTagged|Command::ModelPinned|Command::ModelNext|Command::ModelVerify|Command::AgentRead|Command::AgentNext|Command::AgentDetail|Command::CheckpointRead|Command::DownloadRead|Command::DownloadNext|Command::MarketRead=>self.read(p,c),
            Command::MarketAll|Command::MarketFilterA|Command::MarketFilterB=>{self.market_filter=match c{Command::MarketFilterA=>1,Command::MarketFilterB=>2,_=>0};self.market_offset=0;None},
            Command::MarketPrevious|Command::MarketNext=>{
                #[cfg(all(target_os="linux",feature="marketplace-cache"))]
                if let Some(offset)=self.market_snapshot(p).and_then(|s|if c==Command::MarketPrevious{s.previous(self.market_filter,self.market_offset)}else{s.next(self.market_filter,self.market_offset)}){self.market_offset=offset;}
                None
            },
            Command::CheckpointItems|Command::CheckpointEvents=>{self.checkpoint_events=c==Command::CheckpointEvents;self.checkpoint_offset=0;None},
            Command::CheckpointPrevious|Command::CheckpointNext=>{
                #[cfg(all(target_os="linux",feature="context-checkpoint"))]
                if let Some(offset)=self.checkpoint_snapshot().and_then(|s|if c==Command::CheckpointPrevious{s.previous(self.checkpoint_events,self.checkpoint_offset)}else{s.next(self.checkpoint_events,self.checkpoint_offset)}){self.checkpoint_offset=offset;}
                None
            },
            Command::AgentSelectPrevious=>{self.agent_selected=self.agent_selected.and_then(|i|i.checked_sub(1));None},
            Command::AgentSelectNext=>{self.agent_selected=Some(self.agent_selected.map_or(0,|i|i.saturating_add(1)));None},
            Command::AgentTaskPrevious|Command::AgentTaskNext=>{
                #[cfg(all(target_os="linux",feature="agent-status"))]
                if let Some(offset)=self.agent_snapshot().and_then(|s|if c==Command::AgentTaskPrevious{s.previous_task(self.agent_offset)}else{s.next_task(self.agent_offset)}){self.agent_offset=offset;}
                None
            },
            Command::ModelSelectPrevious=>{self.model_selected=self.model_selected.and_then(|i|i.checked_sub(1));None},
            Command::ModelSelectNext=>{self.model_selected=Some(self.model_selected.map_or(0,|i|i.saturating_add(1)));None},
            Command::CredentialsOpenCodex|Command::CredentialsOpenClaude|Command::PrefApplyAppearance|Command::DbApplyAppearance|Command::DbOpenProjectChat=>return (false,None),
            Command::DbSelectPrevious=>{self.db_selected=self.db_selected.and_then(|i|i.checked_sub(1));None},
            Command::DbSelectNext=>{self.db_selected=Some(self.db_selected.map_or(0,|i|i.saturating_add(1)));None},
            Command::ScheduleSelectPrevious=>{self.schedule_selected=self.schedule_selected.and_then(|i|i.checked_sub(1));None},
            Command::ScheduleSelectNext=>{self.schedule_selected=Some(self.schedule_selected.map_or(0,|i|i.saturating_add(1)));None},
            Command::Poll=>self.poll(p),
            Command::Cancel=>{self.clear_credential_diagnostic();if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Release);}self.result=None;self.provider_selected=None;self.schedule_selected=None;self.db_selected=None;self.db_appearance_applied=false;self.model_selected=None;self.agent_selected=None;self.agent_offset=0;self.checkpoint_events=false;self.checkpoint_offset=0;self.market_filter=0;self.market_offset=0;None},
            Command::ClaudeNativePrepare(_)|Command::ClaudeNativeLaunch|Command::ClaudeNativePoll|Command::ClaudeNativeCancel=>self.native_terminal_command(c),
            Command::CredentialsNextPage|Command::CredentialsPreviousPage|Command::CredentialsRefresh|Command::CredentialsStatus|Command::CredentialsCurrent|Command::CredentialsExact|Command::CredentialsPublished|Command::CredentialsClaudeProfiles|Command::CredentialsClaudeDiagnostic=>self.credentials_page(c),
            Command::ProviderPrevious=>{self.clear_credential_diagnostic();self.provider_selected=self.provider_selected.and_then(|i|i.checked_sub(1));None},
            Command::ProviderNext=>{self.clear_credential_diagnostic();self.provider_selected=Some(self.provider_selected.map_or(0,|i|i+1));None},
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
        let mut rows=vec![if !self.has_source(p){
            tr(l,"Pending service review · drain cancelled read","Revisión de servicio pendiente · finalizar lectura cancelada")
        }else if self.credentials_panel(p){
            tr(l,"Live credential inventory · read-only","Inventario vivo de credenciales · solo lectura")
        }else if self.provider_auth_panel(p){
            tr(l,"Codex authentication intents · independent host authorization required","Intenciones de autenticación Codex · autorización independiente del host obligatoria")
        }else if self.preferences_panel(p){
            tr(l,"Scoped appearance preferences · daemon IPC","Preferencias de apariencia por ámbito · IPC del daemon")
        }else if self.history_ipc_panel(p){
            tr(l,"Explicit daemon history · independent of offline or captured history","Historial explícito del daemon · independiente de historial offline o capturado")
        }else if p==Panel::Context&&self.database_panel(p){
            tr(l,"Canonical saved context and optional historical checkpoint · separate sources","Contexto canónico guardado y checkpoint histórico opcional · fuentes separadas")
        }else if self.checkpoint_panel(p){
            tr(l,"Saved context checkpoint · historical metadata, not current model context","Checkpoint de contexto guardado · metadatos históricos, no contexto actual del modelo")
        }else if self.agent_panel(p){
            tr(l,"Saved delegation status · separate from declared plans and live execution","Estado guardado de delegación · separado de planes declarados y ejecución en vivo")
        }else if self.marketplace_panel(p){
            tr(l,"Saved marketplace metadata · independent of installation, local models and download sources","Metadatos guardados del marketplace · independientes de instalación, modelos locales y descargas")
        }else if self.download_panel(p){
            tr(l,"Scoped saved download queue and optional local model catalog · separate sources","Cola de descargas guardada por ámbito y catálogo local opcional · fuentes separadas")
        }else if self.model_panel(p){
            tr(l,"Model reference catalog · existing local CAS, no runtime load","Catálogo de referencias de modelos · CAS local existente, sin cargar runtime")
        }else if p==Panel::Cluster&&self.database_panel(p){
            tr(l,"Recorded nodes and optional local measurements · separate sources","Nodos registrados y mediciones locales opcionales · fuentes separadas")
        }else if Self::local_panel(p){
            tr(l,"Actual local host observation · separate from example cluster nodes","Observación real del equipo local · separada de los nodos de ejemplo")
        }else if self.schedule_panel(p){
            tr(l,"Project schedules · offline owner-bound read","Automatizaciones del proyecto · lectura offline vinculada al propietario")
        }else if p==Panel::Browser{
            tr(l,"Reviewed browser capture · inert source, no network or model grant","Captura web revisada · fuente inerte, sin red ni permiso para el modelo")
        }else if p==Panel::Providers&&self.sessions_panel(p){
            tr(l,"Saved provider accounts, usage, logical sessions and optional contract review · separate sources","Cuentas de proveedor, consumo, sesiones lógicas guardadas y revisión opcional de contrato · fuentes separadas")
        }else if self.database_panel(p){
            tr(l,"Offline SQLite · direct local owner read","SQLite offline · lectura directa del propietario local")
        }else if p==Panel::Studio{
            tr(l,"Connector metadata laboratory · no packages, accounts or tools installed","Laboratorio de metadatos de conectores · sin paquetes, cuentas ni herramientas instalados")
        }else if p==Panel::Context{tr(l,"Context ledger review · declared metadata only","Revisión del ledger de contexto · solo metadatos declarados")}
        else if p==Panel::Agents{tr(l,"Delegation plan review · no runtime queue","Revisión del plan de delegación · sin cola de ejecución")}
        else{tr(l,"Provider contract review · declared input, not authenticated","Revisión de contrato de proveedor · entrada declarada, sin autenticar")}.into()];
        if p==Panel::Studio&&self.path(p).is_some(){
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
        if let Some(pending)=&self.pending{
            rows.push(if pending.cancel.load(Ordering::Acquire){tr(l,"Cancelled read draining; poll before retry.","Lectura cancelada en curso; consulta antes de repetir.")}
                else if self.credentials_panel(p){tr(l,"Reading local credential service; poll for result.","Consultando servicio local de credenciales; consulta el resultado.")}
                else if Self::local_panel(p){tr(l,"Sampling local counters; poll for result.","Muestreando contadores locales; consulta el resultado.")}
                else if self.checkpoint_panel(p){tr(l,"Reading selected plan or checkpoint; poll for result.","Consultando plan seleccionado o checkpoint; consulta el resultado.")}
                else if self.agent_panel(p){tr(l,"Reading selected plan or saved delegation journal; poll for result.","Consultando plan seleccionado o journal de delegación guardado; consulta el resultado.")}
                else if self.marketplace_panel(p){tr(l,"Reading selected marketplace or other local source; poll for result.","Consultando marketplace u otra fuente local seleccionada; consulta el resultado.")}
                else if self.download_panel(p){tr(l,"Reading selected model or download source; poll for result.","Consultando fuente de modelos o descargas seleccionada; consulta el resultado.")}
                else if self.model_panel(p){tr(l,"Reading or verifying model store; poll for result.","Consultando o verificando almacén de modelos; consulta el resultado.")}
                else if self.schedule_panel(p)||self.database_panel(p){tr(l,"Reading existing database; poll for result.","Consultando base de datos existente; consulta el resultado.")}
                else if self.sessions_panel(p){tr(l,"Reading selected provider/session source; poll for result.","Consultando fuente de proveedor/sesión seleccionada; consulta el resultado.")}
                else{tr(l,"Reading bounded file; poll for result.","Leyendo archivo acotado; consulta el resultado.")}.into());
        }
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.credentials_panel(p){
            rows.extend(self.claude_native_terminal.lines(l));
            if let Some(profile)=self.diagnostic_target(){
                rows.push(format!("{}: {}",tr(l,"Diagnostic profile selector","Selector de perfil de diagnóstico"),profile));
                if let Some(d)=self.credential_diagnostic.as_ref().filter(|d|d.profile()==profile){rows.extend(d.lines(l));}
            }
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
            Ok(Review::Database(r))=>rows.extend(crate::db_review::lines(r,l,self.db_selected)),
            #[cfg(all(target_os="linux",feature="history-ipc"))]
            Ok(Review::HistoryIpc(r))=>rows.extend(r.lines(l)),
            #[cfg(all(target_os="linux",feature="history-ipc"))]
            Ok(Review::HistoryGrants(r))=>rows.extend(r.lines(l)),
            #[cfg(all(target_os="linux",feature="project-scheduler"))]
            Ok(Review::Schedule(r))=>rows.extend(r.lines(l,self.schedule_selected)),
            #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
            Ok(Review::Credentials(r))=>rows.extend(r.lines(self.provider_selected,l)),
            #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
            Ok(Review::ClaudeProfiles(r))=>rows.extend(r.lines(self.provider_selected,l)),
            #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
            Ok(Review::ClaudeDiagnostic{..}|Review::ClaudeNativePrepared(_))=>{}, // receipts only; never replace inventory
            Ok(Review::Browser(r))=>rows.extend(r.lines(l)),
            Ok(Review::ModelCatalog(r))=>rows.extend(r.lines(l,self.model_selected)),
            #[cfg(all(target_os="linux",feature="marketplace-cache"))]
            Ok(Review::Marketplace(r))=>rows.extend(r.lines(l,self.market_filter,self.market_offset)),
            #[cfg(all(target_os="linux",feature="download-review"))]
            Ok(Review::Downloads(r))=>rows.extend(r.lines(l)),
            #[cfg(feature="local-resources")]
            Ok(Review::Resources(r))=>rows.extend(r.lines(l)),
            Ok(Review::Context(r))=>rows.extend(r.lines(l)),
            #[cfg(all(target_os="linux",feature="context-checkpoint"))]
            Ok(Review::ContextCheckpoint(r))=>rows.extend(r.lines(l,self.checkpoint_events,self.checkpoint_offset)),
            Ok(Review::Agents(r))=>rows.extend(r.lines(l)),
            #[cfg(all(target_os="linux",feature="agent-status"))]
            Ok(Review::AgentStatus(r))=>rows.extend(r.lines(l,self.agent_selected,self.agent_offset)),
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
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if p==Panel::Chat{if let Some(c)=&self.history_ipc{rows.push(c.scope_line(l));rows.push(if c.checkpoint_enabled(){
            tr(l,"Independent durable outboxes; switch tabs to review, poll, retry or acknowledge. Confirmed requests recover after restart.","Buzones durables independientes; cambia de pestaña para revisar, consultar, reintentar o reconocer. Las solicitudes confirmadas se recuperan tras reiniciar.").into()
        }else{
            tr(l,"In-memory outboxes are independent; select a tab to review, poll, retry or acknowledge its pending write. Closing loses volatile state.","Los buzones en memoria son independientes; selecciona una pestaña para revisar, consultar, reintentar o reconocer su escritura pendiente. Cerrar pierde el estado volátil.").into()
        });rows.extend(self.history_admin.lines(c,l));}rows.extend(self.history_outbox.lines(l));}
        #[cfg(all(target_os="linux",feature="history-ipc"))]
        if p==Panel::Settings{if let Some(c)=&self.preferences_ipc{rows.extend(self.preferences_view.lines(c,l));}}
        #[cfg(all(target_os="linux",any(feature="history-ipc",feature="diagnostic-ipc")))]
        if p==Panel::Providers{if let Some(c)=&self.provider_auth_ipc{rows.extend(self.provider_auth_view.lines(c,l));}}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if p==Panel::Providers{if let Some(line)=self.published_inventory_line(l){rows.push(line);}}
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
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    #[test]fn selected_claude_diagnostic_preserves_page_even_on_failure(){
        use ai_ipc::product_credentials::{self as wire,Reply,State,Account};
        let mut v=View::default();v.configure_credentials(PathBuf::from("/instance"));
        let r=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,accounts:vec![Account{
            id:"profile".into(),epoch:1,provider:"claude".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}],..Default::default()};
        let page=crate::product_credentials_view::Snapshot::new(crate::product_credentials_view::first(),r,vec![]).unwrap();
        v.result=Some((Panel::Providers,Ok(Review::Credentials(page))));v.provider_selected=Some(0);
        assert_eq!(v.diagnostic_target(),Some("profile"));assert!(v.action(Panel::Providers,Command::CredentialsClaudeDiagnostic).is_some());
        let(tx,rx)=mpsc::sync_channel(1);v.credential_diagnostic_pending=true;
        v.pending=Some(Pending{panel:Panel::Providers,cancel:Arc::new(AtomicBool::new(false)),rx});
        tx.send(Ok(Review::ClaudeDiagnostic{profile:"profile".into(),result:Err(Failure::Io)})).ok().unwrap();
        let ticket=v.arm_read_poll().unwrap();let(changed,notice)=v.wake_read_poll(Panel::Providers,ticket);
        assert!(changed&&notice==Some(Notice::Failed));
        assert_eq!(v.provider_count(),1);assert_eq!(v.provider_selected,Some(0));
        assert!(v.apply(Panel::Providers,v.revision,Command::ProviderPrevious).0);
        assert!(v.diagnostic_target().is_none());
        v.configure_claude_diagnostic("unregistered".into());assert_eq!(v.diagnostic_target(),Some("unregistered"));
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]fn receipt_pump_drains_active_parked_admin_and_preferences_without_touching_other_panel()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::preferences_ipc::split_startup_args(vec!["fixtures".into(),"--preferences-ipc".into(),
            dir.path().as_os_str().to_owned(),"workspace".into(),"w".into()])?else{panic!("preferences");};
        let mut v=View::default();v.configure_preferences_ipc(config);
        let(active,active_tx)=crate::history_ipc::Outbox::test_running("active");
        let(parked,parked_tx)=crate::history_ipc::Outbox::test_running("parked");
        let(admin,admin_tx)=crate::history_ipc::admin::Admin::test_running();
        let(pref,pref_tx)=crate::preferences_ipc::View::test_running();
        v.history_outbox=active;v.parked_history_outboxes.insert("parked".into(),parked);
        v.history_admin=admin;v.preferences_view=pref;
        v.result=Some((Panel::Studio,Ok(Review::Manifest(m("1").map_err(|_|io::Error::other("manifest"))?))));
        let t=v.arm_read_poll().unwrap();let revision=v.revision;
        assert!(!v.wake_read_poll(Panel::Studio,t).0);assert_eq!(v.revision,revision);
        let t=v.arm_read_poll().unwrap();
        active_tx.send(Ok(5)).ok().unwrap();parked_tx.send(Err(Failure::Io)).ok().unwrap();
        admin_tx.send(Err(Failure::Io)).ok().unwrap();pref_tx.send(Err(Failure::Io)).ok().unwrap();
        assert!(v.wake_read_poll(Panel::Studio,t).0);
        assert!(v.history_outbox.saved());assert!(v.parked_history_outboxes["parked"].uncertain());
        assert!(v.history_admin.busy()&&!v.history_admin.running());
        assert!(!v.preferences_view.running()&&v.preferences_view.appearance().is_none());
        assert!(matches!(&v.result,Some((Panel::Studio,Ok(Review::Manifest(_))))));
        assert_eq!(v.revision,revision+1);assert!(v.arm_read_poll().is_none());
        assert!(!v.wake_read_poll(Panel::Studio,t).0);Ok(())
    }
    #[test]fn automatic_read_delivery_fences_timers_and_discards_cancelled_results()->Result<(),Failure>{
        let mut v=View::default();v.configure(config().map_err(|_|Failure::Io)?);
        let(tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Studio,cancel:Arc::clone(&cancel),rx});
        let first=v.arm_read_poll().unwrap();assert!(v.arm_read_poll().is_none());
        let revision=v.revision;
        assert!(!v.wake_read_poll(Panel::Studio,first).0);assert_eq!(v.revision,revision);
        let second=v.arm_read_poll().unwrap();assert_ne!(first,second);
        assert!(!v.wake_read_poll(Panel::Studio,first).0);
        tx.send(Ok(Review::Manifest(m("1")?))).map_err(|_|Failure::Io)?;
        assert!(v.wake_read_poll(Panel::Studio,second).0);
        assert!(matches!(&v.result,Some((Panel::Studio,Ok(Review::Manifest(_))))));assert_eq!(v.revision,revision+1);
        assert!(v.arm_read_poll().is_none());
        let(tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Studio,cancel:Arc::clone(&cancel),rx});
        let third=v.arm_read_poll().unwrap();
        v.navigate(Panel::Studio,Panel::Providers);assert!(cancel.load(Ordering::Acquire));
        tx.send(Ok(Review::Manifest(m("2")?))).map_err(|_|Failure::Io)?;
        assert!(!v.wake_read_poll(Panel::Providers,second).0);
        assert!(v.wake_read_poll(Panel::Providers,third).0);
        assert!(v.pending.is_none()&&v.result.is_none());assert!(v.arm_read_poll().is_none());
        let(tx,rx)=mpsc::sync_channel(1);
        v.pending=Some(Pending{panel:Panel::Studio,cancel:Arc::new(AtomicBool::new(false)),rx});
        let fourth=v.arm_read_poll().unwrap();drop(tx);
        assert!(v.apply(Panel::Studio,v.revision,Command::Poll).0);
        assert!(!v.wake_read_poll(Panel::Studio,fourth).0);
        Ok(())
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
            assert!(v.visible(p));assert_eq!(v.controls(p).len(),match p{Panel::Chat=>13,Panel::Library=>14,Panel::Settings=>5,_=>3});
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
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    #[test]fn schedule_controls_and_drain_from_unconfigured_panel()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--project-scheduler".into(),dir.path().join("data").into_os_string(),dir.path().join("scheduler").into_os_string(),"p".into()];
        let (_,Some(config))=crate::schedule_review::split_startup_args(args)?else{panic!("missing config");};
        let mut v=View::default();v.configure_schedule(config);
        assert!(v.action(Panel::Jobs,Command::Read).is_some());
        assert!(v.action(Panel::Jobs,Command::ScheduleNext).is_none());
        assert!(v.action(Panel::Jobs,Command::Apply).is_none());
        let(tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Jobs,cancel:Arc::clone(&cancel),rx});
        v.navigate(Panel::Jobs,Panel::Overview);
        assert!(cancel.load(Ordering::Acquire));assert!(v.visible(Panel::Overview));
        assert!(v.action(Panel::Overview,Command::Read).is_none());
        assert!(tx.send(Err(Failure::Io)).is_ok());
        assert!(v.apply(Panel::Overview,v.revision,Command::Poll).0);
        assert!(!v.visible(Panel::Overview));assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn real_catalog_selection_is_revision_bound_and_next_is_typed()->io::Result<()>{
        use ai_persistence::{ConversationSummary,OfflineSnapshot,OfflineRequest};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing configuration");};
        let id=ConversationId::parse("actual-chat").map_err(|_|io::Error::other("invalid ID"))?;
        let mut v=View::default();v.configure_db(config);
        v.result=Some((Panel::Chat,Ok(Review::Database(OfflineSnapshot::Conversations{
            after:None,records:vec![ConversationSummary{id:id.clone(),created_ms:1,title:None}],titles:Default::default(),next:Some(id.clone()),
        }))));
        assert!(v.action(Panel::Chat,Command::DbOpenChat).is_none());
        assert!(matches!(v.db_request(Panel::Chat,Command::DbNext),Some(OfflineRequest::Conversations{after:Some(i)}) if i==id));
        assert!(v.apply(Panel::Chat,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Chat,Command::DbOpenChat),Some(OfflineRequest::Chat{chat,after:0}) if chat==id));
        assert!(!v.apply(Panel::Chat,0,Command::DbOpenChat).0);
        assert!(v.action(Panel::Chat,Command::DbSelectNext).is_none());
        v.navigate(Panel::Chat,Panel::Library);
        assert!(v.db_selected.is_none());assert!(v.result.is_none());assert!(v.action(Panel::Chat,Command::DbOpenChat).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="project-scheduler"))]
    #[test]fn schedule_selection_is_revision_bound()->io::Result<()>{
        use crate::schedule_review::{Query,test_jobs};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--project-scheduler".into(),dir.path().join("data").into_os_string(),dir.path().join("scheduler").into_os_string(),"p".into()];
        let (_,Some(config))=crate::schedule_review::split_startup_args(args)?else{panic!("missing config");};
        let mut v=View::default();v.configure_schedule(config);
        v.result=Some((Panel::Jobs,Ok(Review::Schedule(test_jobs()?))));
        assert!(v.action(Panel::Jobs,Command::ScheduleOccurrences).is_none());
        assert!(v.apply(Panel::Jobs,0,Command::ScheduleSelectNext).0);
        assert_eq!(v.schedule_query(Command::ScheduleOccurrences),Some(Query::Occurrences{job:"job-a".into(),after:None}));
        assert!(!v.apply(Panel::Jobs,0,Command::ScheduleOccurrences).0);
        assert!(v.apply(Panel::Jobs,1,Command::ScheduleSelectNext).0);
        assert_eq!(v.schedule_query(Command::ScheduleOccurrences),Some(Query::Occurrences{job:"job-b".into(),after:None}));
        assert!(v.action(Panel::Jobs,Command::ScheduleSelectNext).is_none());
        v.navigate(Panel::Jobs,Panel::Chat);
        assert!(v.schedule_selected.is_none());assert!(v.action(Panel::Jobs,Command::ScheduleOccurrences).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn library_selection_and_appearance_are_scope_and_revision_bound()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,PreferenceScope,ProjectRecord,ResolvedPreference,Setting,Theme};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing config");};
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("invalid workspace"))?;
        let p=ProjectId::parse("p").map_err(|_|io::Error::other("invalid project"))?;
        let retired=ProjectId::parse("retired").map_err(|_|io::Error::other("invalid project"))?;
        let mut v=View::default();v.configure_db(config);
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::Projects{workspace:w.clone(),after:None,
            records:vec![ProjectRecord{id:p.clone(),workspace:w.clone(),retired:false,display_name:p.as_str().into()},ProjectRecord{id:retired.clone(),workspace:w.clone(),retired:true,display_name:retired.as_str().into()}],names:Default::default(),next:None}))));
        assert!(v.apply(Panel::Library,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Library,Command::DbSelectedPreferences),Some(OfflineRequest::Preferences{scope:PreferenceScope::Project(id)}) if id==p));
        assert!(v.action(Panel::Chat,Command::DbNext).is_none());
        assert!(v.apply(Panel::Library,1,Command::DbSelectNext).0);
        assert!(v.action(Panel::Library,Command::DbSelectedPreferences).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::Preferences{scope:PreferenceScope::Project(p),
            theme:Some(ResolvedPreference{value:Setting::Theme(Theme::Dark),source:PreferenceScope::Workspace(w)}),language:None}))));
        assert!(v.take_db_appearance(Panel::Settings,2).is_none());
        assert!(v.take_db_appearance(Panel::Library,1).is_none());
        assert_eq!(v.take_db_appearance(Panel::Library,2),Some((Some(crate::Theme::Dark),None)));
        assert!(v.take_db_appearance(Panel::Library,3).is_none());Ok(())
    }
    #[cfg(feature="local-resources")]
    #[test]fn local_resources_are_explicit_and_never_grant_cluster_controls(){
        let mut v=View::default();
        for p in [Panel::Cluster,Panel::Performance]{
            assert!(v.visible(p));assert_eq!(v.controls(p).len(),3);
            assert!(v.action(p,Command::Read).is_some());assert!(v.action(p,Command::Apply).is_none());
            assert!(v.action(p,Command::Poll).is_none());
        }
        let (tx,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));
        v.pending=Some(Pending{panel:Panel::Cluster,cancel:Arc::clone(&cancel),rx});
        assert!(v.action(Panel::Performance,Command::Read).is_none());
        v.navigate(Panel::Cluster,Panel::Performance);
        assert!(cancel.load(Ordering::Acquire));
        let _=tx.send(Err(Failure::Cancelled));
        assert!(v.apply(Panel::Performance,1,Command::Poll).0);
        assert!(v.result.is_none());assert!(v.action(Panel::Performance,Command::Read).is_some());
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn logical_sessions_do_not_enable_provider_account_actions()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,SessionSummary};
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--offline-db".into(),dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()];
        let (_,Some(config))=crate::db_review::split_startup_args(args)?else{panic!("missing config");};
        let mut v=View::default();v.configure_db(config);
        assert!(v.action(Panel::Providers,Command::Read).is_some());
        assert!(v.action(Panel::Providers,Command::DbSessions).is_some());
        assert!(v.action(Panel::Providers,Command::Apply).is_none());
        let id=ai_domain::SessionId::parse("s").map_err(|_|io::Error::other("session ID"))?;
        let chat=ConversationId::parse("c").map_err(|_|io::Error::other("chat ID"))?;
        v.result=Some((Panel::Providers,Ok(Review::Database(OfflineSnapshot::Sessions{after:None,
            records:vec![SessionSummary{id:id.clone(),conversation:chat,created_ms:1,closed_ms:None}],next:Some(id.clone())}))));
        assert!(matches!(v.db_request(Panel::Providers,Command::DbNext),Some(OfflineRequest::Sessions{after:Some(i)}) if i==id));
        assert!(v.action(Panel::Library,Command::DbNext).is_none());
        v.navigate(Panel::Providers,Panel::Library);assert!(v.result.is_none());Ok(())
    }
    #[test]fn model_catalog_controls_are_source_and_selection_bound()->io::Result<()>{
        let dir=tempfile::tempdir()?;let mut v=View::default();
        assert!(v.action(Panel::Models,Command::Read).is_none());
        v.configure_model_catalog(dir.path().to_path_buf());
        assert!(v.action(Panel::Models,Command::Read).is_some());
        assert!(v.action(Panel::Models,Command::ModelTagged).is_some());
        assert!(v.action(Panel::Models,Command::ModelPinned).is_some());
        assert!(v.action(Panel::Models,Command::ModelNext).is_none());
        assert!(v.action(Panel::Models,Command::ModelVerify).is_none());
        assert!(v.action(Panel::Providers,Command::ModelTagged).is_none());
        assert!(!v.apply(Panel::Models,0,Command::ModelVerify).0);
        assert!(!dir.path().join("model-store.lock").exists());Ok(())
    }
    #[cfg(all(target_os="linux",feature="agent-status"))]
    #[test]fn saved_agent_controls_do_not_grant_dispatch()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::agent_status::split_startup_args(vec!["fixtures".into(),"--agent-status".into(),dir.path().join("data").into_os_string(),dir.path().join("catalog").into_os_string(),"chat".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_agent_status(config);
        assert!(v.action(Panel::Agents,Command::AgentRead).is_some());
        assert!(v.action(Panel::Agents,Command::Read).is_none());
        assert!(v.action(Panel::Agents,Command::AgentDetail).is_none());
        assert!(v.action(Panel::Agents,Command::Apply).is_none());
        assert!(v.action(Panel::Chat,Command::AgentRead).is_none());
        assert!(!v.apply(Panel::Agents,1,Command::AgentRead).0);Ok(())
    }
    #[cfg(all(target_os="linux",feature="context-checkpoint"))]
    #[test]fn checkpoint_controls_do_not_grant_restore_or_compaction()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::context_checkpoint::split_startup_args(vec!["fixtures".into(),"--context-checkpoint".into(),
            dir.path().join("data").into_os_string(),"chat".into(),dir.path().join("record").into_os_string(),"1".into(),"a".repeat(64).into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_context_checkpoint(config);
        assert!(v.action(Panel::Context,Command::CheckpointRead).is_some());
        assert!(v.action(Panel::Context,Command::CheckpointEvents).is_none());
        assert!(v.action(Panel::Context,Command::Apply).is_none());
        assert!(v.action(Panel::Context,Command::Read).is_none());
        assert!(v.action(Panel::Agents,Command::CheckpointRead).is_none());
        assert!(!v.apply(Panel::Context,1,Command::CheckpointRead).0);Ok(())
    }
    #[cfg(all(target_os="linux",feature="download-review"))]
    #[test]fn downloads_and_model_inventory_are_independent_sources()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::download_review::split_startup_args(vec!["fixtures".into(),"--download-review".into(),
            dir.path().join("data").into_os_string(),dir.path().join("cas").into_os_string(),"project".into(),"p".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_download(config);
        assert!(v.action(Panel::Models,Command::DownloadRead).is_some());
        assert!(v.action(Panel::Models,Command::Read).is_none());
        assert!(v.action(Panel::Models,Command::DownloadNext).is_none());
        assert!(v.action(Panel::Jobs,Command::DownloadRead).is_none());
        v.configure_model_catalog(dir.path().join("models"));
        assert!(v.action(Panel::Models,Command::Read).is_some());
        assert!(v.action(Panel::Models,Command::DownloadRead).is_some());Ok(())
    }
    #[cfg(all(target_os="linux",feature="marketplace-cache"))]
    #[test]fn cache_cannot_install_or_grant_tools()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::marketplace_review::split_startup_args(vec!["fixtures".into(),"--marketplace-cache".into(),
            dir.path().join("cache").into_os_string(),"a".repeat(64).into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_marketplace(config);
        for p in [Panel::Studio,Panel::Models]{
            assert!(v.action(p,Command::MarketRead).is_some());
            assert!(v.action(p,Command::MarketFilterA).is_none());
            assert!(v.action(p,Command::Apply).is_none());
            assert!(v.action(p,Command::Read).is_none());
        }
        assert!(v.action(Panel::Providers,Command::MarketRead).is_none());
        assert!(!v.apply(Panel::Studio,1,Command::MarketRead).0);Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn authority_selection_does_not_change_conversation_or_enable_consent()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,offline_authority::{View as AuthorityView,Query,Question,QuestionState}};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"startup".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let chat=ConversationId::parse("selected").map_err(|_|io::Error::other("chat"))?;
        let q=Question{id:"q".into(),run:ai_domain::RunId::parse("r").map_err(|_|io::Error::other("run"))?,
            session:ai_domain::SessionId::parse("s").map_err(|_|io::Error::other("session"))?,created_ms:1,updated_ms:1,
            expires_ms:Some(2),state:QuestionState::Pending,answer_versions:0,complete:false,blockers:1};
        v.result=Some((Panel::Chat,Ok(Review::Database(OfflineSnapshot::Authority{chat:chat.clone(),
            view:AuthorityView::Questions{pending_only:true,rows:vec![q],next:Some("q".into())}}))));
        assert!(v.action(Panel::Chat,Command::DbAuthorityDetail).is_none());
        assert!(v.apply(Panel::Chat,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Chat,Command::DbAuthorityDetail),Some(OfflineRequest::Authority{chat:c,query:Query::Answers{question,after:0}}) if c==chat&&question=="q"));
        assert!(matches!(v.db_request(Panel::Chat,Command::DbToolCalls),Some(OfflineRequest::Authority{chat:c,query:Query::Calls{pending_only:false,..}}) if c==chat));
        assert!(matches!(v.db_request(Panel::Chat,Command::Read),Some(OfflineRequest::Chat{chat:c,after:0}) if c==chat));
        assert!(v.action(Panel::Chat,Command::Apply).is_none());
        assert!(v.action(Panel::Library,Command::DbAuthorityDetail).is_none());
        v.navigate(Panel::Chat,Panel::Library);assert!(v.result.is_none());assert!(v.db_selected.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn provider_history_keeps_epoch_and_never_grants_account_action()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,offline_providers::{View as ProviderView,Query,Account,AccountKey,Provider,Billing}};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"c".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let key=AccountKey{id:"a".into(),epoch:2};
        let a=Account{key:key.clone(),provider:Provider::Codex,billing:Billing::Subscription,bound_ms:1,revoked_ms:None,latest:None};
        v.result=Some((Panel::Providers,Ok(Review::Database(OfflineSnapshot::Providers{
            view:ProviderView::Accounts{unrevoked_only:true,rows:vec![a],next:Some(key.clone())}}))));
        assert!(v.action(Panel::Providers,Command::DbProviderDetail).is_none());
        assert!(v.apply(Panel::Providers,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Providers,Command::DbProviderDetail),Some(OfflineRequest::Providers{query:Query::Sessions{account,after:None}}) if account==key));
        assert!(matches!(v.db_request(Panel::Providers,Command::DbNext),Some(OfflineRequest::Providers{query:Query::Accounts{unrevoked_only:true,after:Some(a)}}) if a==key));
        assert!(v.action(Panel::Providers,Command::Apply).is_none());
        assert!(v.action(Panel::Chat,Command::DbProviderDetail).is_none());
        v.navigate(Panel::Providers,Panel::Chat);assert!(v.result.is_none());assert!(v.db_selected.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn project_navigation_keeps_canonical_selected_chat()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,ConversationSummary,ProjectRecord};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"startup".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("workspace"))?;
        let p=ProjectId::parse("p").map_err(|_|io::Error::other("project"))?;
        let c=ConversationId::parse("selected").map_err(|_|io::Error::other("chat"))?;
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::Projects{workspace:w.clone(),after:None,
            records:vec![ProjectRecord{id:p.clone(),workspace:w.clone(),retired:false,display_name:"Name".into()}],
            names:Default::default(),next:None}))));
        assert!(v.action(Panel::Library,Command::DbProjectChats).is_none());
        assert!(v.apply(Panel::Library,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Library,Command::DbProjectChats),Some(OfflineRequest::ProjectConversations{project,after:None}) if project==p));
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::ProjectConversations{project:p,workspace:w.clone(),
            records:vec![ConversationSummary{id:c.clone(),created_ms:1,title:Some("Named".into())}],
            titles:Default::default(),next:Some(c.clone())}))));
        v.db_selected=None;
        assert!(v.action(Panel::Library,Command::DbOpenProjectChat).is_none());
        assert!(matches!(v.db_request(Panel::Library,Command::DbProjectChatsParent),Some(OfflineRequest::Projects{workspace,after:None}) if workspace==w));
        assert!(v.apply(Panel::Library,1,Command::DbSelectNext).0);
        assert!(!v.take_project_chat(Panel::Chat,2));assert!(!v.take_project_chat(Panel::Library,1));
        assert!(v.take_project_chat(Panel::Library,2));
        v.navigate(Panel::Library,Panel::Chat);
        assert!(matches!(v.db_request(Panel::Chat,Command::Read),Some(OfflineRequest::Chat{chat,after:0}) if chat==c));
        assert!(v.result.is_none());assert!(v.db_selected.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn extensions_are_exact_scope_and_do_not_grant_actions()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,PreferenceScope,ExtensionPage};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"chat".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        assert!(matches!(v.db_request(Panel::Settings,Command::DbExtensionsGlobal),Some(OfflineRequest::Extensions{scope:PreferenceScope::Global,after:None})));
        assert!(matches!(v.db_request(Panel::Settings,Command::DbExtensionsWorkspace),Some(OfflineRequest::Extensions{scope:PreferenceScope::Workspace(w),after:None}) if w.as_str()=="w"));
        assert!(v.action(Panel::Library,Command::DbExtensionsSelected).is_none());
        assert!(v.action(Panel::Studio,Command::DbExtensionsGlobal).is_none());
        v.result=Some((Panel::Settings,Ok(Review::Database(OfflineSnapshot::Extensions{scope:PreferenceScope::Global,page:ExtensionPage{records:vec![],next:Some("ext".into())}}))));
        assert!(matches!(v.db_request(Panel::Settings,Command::DbNext),Some(OfflineRequest::Extensions{scope:PreferenceScope::Global,after:Some(id)}) if id=="ext"));
        assert!(v.action(Panel::Settings,Command::DbApplyAppearance).is_none());
        assert!(v.action(Panel::Settings,Command::Apply).is_none());
        v.navigate(Panel::Settings,Panel::Library);assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn project_tests_and_memory_require_exact_selected_project()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,ProjectRecord,MemoryConsent,TestJobPage};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"chat".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("workspace"))?;
        let p=ProjectId::parse("p").map_err(|_|io::Error::other("project"))?;
        assert!(v.action(Panel::Library,Command::DbProjectTests).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::Projects{workspace:w.clone(),after:None,
            records:vec![ProjectRecord{id:p.clone(),workspace:w.clone(),retired:false,display_name:"Name".into()}],
            names:Default::default(),next:None}))));
        assert!(v.action(Panel::Library,Command::DbProjectMemory).is_none());
        assert!(v.apply(Panel::Library,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Library,Command::DbProjectTests),Some(OfflineRequest::TestJobs{project,after:None}) if project==p));
        assert!(matches!(v.db_request(Panel::Library,Command::DbProjectMemory),Some(OfflineRequest::ProjectMemory{project,consent:None,after:None}) if project==p));
        assert!(v.action(Panel::Chat,Command::DbProjectMemory).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::TestJobs{project:p.clone(),page:TestJobPage{records:vec![],next:Some("test".into())}}))));
        assert!(matches!(v.db_request(Panel::Library,Command::DbNext),Some(OfflineRequest::TestJobs{project,after:Some(id)}) if project==p&&id=="test"));
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::ProjectMemory{project:p.clone(),consent:Some(MemoryConsent{revision:3,enabled:true,recorded_ms:1}),
            observed_ms:2,records:vec![],next:Some("mem".into())}))));
        assert!(matches!(v.db_request(Panel::Library,Command::DbNext),Some(OfflineRequest::ProjectMemory{project,consent:Some(3),after:Some(id)}) if project==p&&id=="mem"));
        assert!(v.action(Panel::Library,Command::DbApplyAppearance).is_none());
        assert!(v.action(Panel::Library,Command::Apply).is_none());
        v.navigate(Panel::Library,Panel::Chat);assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn distributed_controls_keep_sources_and_epochs_separate()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,NodeKey,offline_distributed::{NodeView,NodeQuery,NodeRow,DelegationQuery}};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"chat".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        assert!(v.action(Panel::Cluster,Command::DbNodes).is_some());
        assert!(v.action(Panel::Cluster,Command::DbDistributedDetail).is_none());
        assert!(v.action(Panel::Models,Command::DbNodes).is_none());
        let key=NodeKey{id:"node".into(),epoch:2};
        v.result=Some((Panel::Cluster,Ok(Review::Database(OfflineSnapshot::Nodes{view:NodeView::Catalog{
            rows:vec![NodeRow{key:key.clone(),paired_ms:1,expires_ms:2,revoked_ms:None}],next:Some("node".into()),observed_ms:3}}))));
        assert!(v.apply(Panel::Cluster,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Cluster,Command::DbDistributedDetail),Some(OfflineRequest::Nodes{query:NodeQuery::Detail{key:k,after:None}}) if k==key));
        assert!(v.action(Panel::Cluster,Command::Apply).is_none());
        v.navigate(Panel::Cluster,Panel::Agents);
        assert!(matches!(v.db_request(Panel::Agents,Command::DbDelegation),Some(OfflineRequest::Delegation{chat,query:DelegationQuery::Catalog{after:None}}) if chat.as_str()=="chat"));
        assert!(v.result.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn sync_and_inventory_controls_preserve_scope_and_cursor()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,WorkspaceRecord,PreferenceScope,SnapshotPage,InstalledModelPage,InstalledModelCursor};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"chat".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let w=WorkspaceId::parse("w").map_err(|_|io::Error::other("workspace"))?;
        assert!(v.action(Panel::Library,Command::DbSnapshots).is_none());
        assert!(v.action(Panel::Chat,Command::DbInstalledModels).is_none());
        assert!(v.action(Panel::Library,Command::DbInstalledModels).is_some());
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::Workspaces{after:None,records:vec![WorkspaceRecord{id:w.clone(),retired:false}],next:None}))));
        assert!(v.apply(Panel::Library,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Library,Command::DbSnapshots),Some(OfflineRequest::SnapshotLeases{workspace,after:None}) if workspace==w));
        assert!(matches!(v.db_request(Panel::Library,Command::DbPatches),Some(OfflineRequest::PatchBundles{workspace,after:None}) if workspace==w));
        assert!(matches!(v.db_request(Panel::Library,Command::DbSavedAttachments),Some(OfflineRequest::SavedAttachments{scope:PreferenceScope::Workspace(workspace),after:None}) if workspace==w));
        assert!(v.action(Panel::Library,Command::DbProjectRoots).is_none());
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::SnapshotLeases{workspace:w.clone(),page:SnapshotPage{records:vec![],next:Some("snap".into())},observed_ms:1}))));
        assert!(matches!(v.db_request(Panel::Library,Command::DbNext),Some(OfflineRequest::SnapshotLeases{workspace,after:Some(id)}) if workspace==w&&id=="snap"));
        let key=InstalledModelCursor{id:"model".into(),revision:3};
        v.result=Some((Panel::Library,Ok(Review::Database(OfflineSnapshot::InstalledModels{page:InstalledModelPage{records:vec![],next:Some(key.clone())}}))));
        assert!(matches!(v.db_request(Panel::Library,Command::DbNext),Some(OfflineRequest::InstalledModels{after:Some(k)}) if k==key));
        assert!(v.action(Panel::Library,Command::Apply).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn context_controls_keep_exact_session_and_revision()->io::Result<()>{
        use ai_persistence::{OfflineSnapshot,OfflineRequest,SessionSummary,TokenObservation,offline_context::{View as ContextView,Revision}};
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=crate::db_review::split_startup_args(vec!["fixtures".into(),"--offline-db".into(),
            dir.path().as_os_str().to_owned(),"w".into(),"chat".into(),"0".into()])?else{panic!("missing config")};
        let mut v=View::default();v.configure_db(config);
        let session=ai_domain::SessionId::parse("s").map_err(|_|io::Error::other("session"))?;
        let chat=ai_domain::ConversationId::parse("chat").map_err(|_|io::Error::other("chat"))?;
        assert!(v.action(Panel::Context,Command::DbSessions).is_some());
        assert!(v.action(Panel::Context,Command::DbContextOpen).is_none());
        assert!(v.action(Panel::Context,Command::DbProviderAccounts).is_none());
        v.result=Some((Panel::Context,Ok(Review::Database(OfflineSnapshot::Sessions{after:None,
            records:vec![SessionSummary{id:session.clone(),conversation:chat,created_ms:1,closed_ms:None}],next:None}))));
        assert!(v.apply(Panel::Context,0,Command::DbSelectNext).0);
        assert!(matches!(v.db_request(Panel::Context,Command::DbContextOpen),Some(OfflineRequest::Context{session:s,revision:None,offset:0}) if s==session));
        v.result=Some((Panel::Context,Ok(Review::Database(OfflineSnapshot::Context{view:ContextView{session:session.clone(),policy:None,assessment:None,observed_ms:3,
            revision:Some(Revision{revision:2,parent:Some(1),latest:true,sealed_ms:2,available_tokens:1000,total_tokens:TokenObservation::Unknown,
                member_count:17,offset:0,members:vec![],next:Some(15),change:None})}}))));
        assert!(matches!(v.db_request(Panel::Context,Command::DbNext),Some(OfflineRequest::Context{session:s,revision:Some(2),offset:15}) if s==session));
        assert!(matches!(v.db_request(Panel::Context,Command::DbContextParent),Some(OfflineRequest::Context{session:s,revision:Some(1),offset:0}) if s==session));
        assert!(matches!(v.db_request(Panel::Context,Command::DbContextLatest),Some(OfflineRequest::Context{session:s,revision:None,offset:0}) if s==session));
        assert!(v.action(Panel::Context,Command::Apply).is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]fn history_switch_invalidates_old_revision_and_preserves_exact_destination()->io::Result<()>{
        let dir=tempfile::tempdir()?;let mut v=View::default();
        let (_,Some(c))=crate::history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        v.configure_history_ipc(c)?;
        assert!(v.action(Panel::Chat,Command::HistoryChatNext).is_some());
        assert!(v.action(Panel::Settings,Command::HistoryChatNext).is_none());
        assert!(v.switch_history_chat(Panel::Chat,0,Command::HistoryChatNext));
        assert!(!v.switch_history_chat(Panel::Chat,0,Command::HistoryChatPrevious));
        assert!(v.history_ipc.as_ref().is_some_and(|c|c.chat().as_str()=="b"));
        assert!(v.action(Panel::Chat,Command::HistoryIpcNext).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryChatNext).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryChatSelect(1)).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryChatSelect(16)).is_none());
        assert!(v.switch_history_chat(Panel::Chat,v.revision,Command::HistoryChatSelect(0)));Ok(())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]fn history_volatile_outboxes_park_exact_requests_and_fence_actions()->io::Result<()>{
        let dir=tempfile::tempdir()?;let mut v=View::default();
        let (_,Some(c))=crate::history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        v.configure_history_ipc(c)?;
        let token=crate::ComposerToken{chat_generation:1,revision:2};
        assert!(v.history_outbox.stage(v.history_ipc.as_ref().unwrap(),token,"first"));
        let confirm=v.action(Panel::Chat,Command::HistoryIpcConfirmSave).unwrap();
        assert_eq!(v.history_pending_label("a",Locale::En),Some("review"));
        assert!(v.switch_history_chat(Panel::Chat,v.revision,Command::HistoryChatSelect(1)));
        assert!(v.history_outbox.idle());assert_eq!(v.history_pending_label("a",Locale::En),Some("review"));
        assert!(v.action(Panel::Chat,Command::HistoryIpcConfirmSave).is_none());
        let Action::ServiceReview{panel,revision,command}=confirm else{panic!("confirm")};
        assert!(!v.apply(panel,revision,command).0);
        assert!(v.history_outbox.stage(v.history_ipc.as_ref().unwrap(),token,"second"));
        assert_eq!(v.history_close_state().map(|(_,n,running)|(n,running)),Some((2,false)));
        assert!(v.switch_history_chat(Panel::Chat,v.revision,Command::HistoryChatSelect(0)));
        assert!(v.history_outbox.lines(Locale::En).iter().any(|l|l=="first"));
        assert!(!v.history_outbox.lines(Locale::En).iter().any(|l|l=="second"));
        assert!(v.apply(Panel::Chat,v.revision,Command::HistoryIpcCancelReview).0);
        assert!(v.history_outbox.idle());assert_eq!(v.history_pending_label("b",Locale::En),Some("review"));
        assert!(v.switch_history_chat(Panel::Chat,v.revision,Command::HistoryChatSelect(1)));
        assert!(v.history_outbox.lines(Locale::En).iter().any(|l|l=="second"));
        assert!(v.apply(Panel::Chat,v.revision,Command::HistoryIpcCancelReview).0);
        assert!(v.history_close_state().is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]fn history_durable_recovers_all_chats_without_auto_retry()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let dir=tempfile::tempdir()?;let journal=tempfile::tempdir()?;
        for p in [dir.path(),journal.path()]{std::fs::set_permissions(p,std::fs::Permissions::from_mode(0o700))?;}
        let args=||vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"a,b".into(),"--durable-outbox".into(),journal.path().as_os_str().to_owned()];
        {
            let (_,Some(mut c))=crate::history_ipc::split_startup_args(args())?else{panic!("config")};
            c.test_persist("stable-a","first")?;assert!(c.switch(true));c.test_persist("stable-b","second")?;
        }
        let (_,Some(c))=crate::history_ipc::split_startup_args(args())?else{panic!("config")};
        let mut v=View::default();v.configure_history_ipc(c)?;
        assert_eq!(v.history_pending_label("a",Locale::En),Some("outcome unknown"));
        assert_eq!(v.history_pending_label("b",Locale::En),Some("outcome unknown"));
        assert_eq!(v.history_close_state().map(|(_,n,running)|(n,running)),Some((2,false)));
        assert!(!v.history_checkpoint_available());
        let stale=v.revision;
        assert!(v.switch_history_chat(Panel::Chat,stale,Command::HistoryChatSelect(1)));
        assert!(!v.apply(Panel::Chat,stale,Command::HistoryIpcRetrySave).0);
        assert!(v.history_outbox.lines(Locale::En).iter().any(|l|l=="second"));
        assert!(!v.history_outbox.lines(Locale::En).iter().any(|l|l=="first"));
        assert!(v.action(Panel::Chat,Command::HistoryIpcRetrySave).is_some());
        assert!(v.action(Panel::Chat,Command::HistoryIpcReadReceipt).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryIpcAfterReceipt).is_none());
        assert!(v.action(Panel::Chat,Command::HistoryIpcCancelReview).is_none());
        assert!(v.switch_history_chat(Panel::Chat,v.revision,Command::HistoryChatSelect(0)));
        assert!(v.history_outbox.lines(Locale::En).iter().any(|l|l=="first"));Ok(())
    }
    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]fn history_ipc_controls_require_explicit_source_and_chat_panel()->io::Result<()>{
        let dir=tempfile::tempdir()?;let mut v=View::default();
        assert!(v.action(Panel::Chat,Command::HistoryIpcRead).is_none());
        let (_,Some(config))=crate::history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"chat".into()])?else{panic!("missing config")};
        v.configure_history_ipc(config)?;
        assert!(v.action(Panel::Chat,Command::HistoryIpcRead).is_some());
        assert!(v.action(Panel::Chat,Command::HistoryIpcNext).is_none());
        assert!(v.action(Panel::Library,Command::HistoryIpcRead).is_none());
        assert!(v.action(Panel::Chat,Command::Read).is_none());
        assert!(v.action(Panel::Chat,Command::Apply).is_none());
        assert!(!dir.path().join(ai_ipc::linux::HISTORY_SOCKET_NAME).exists());Ok(())
    }
    #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
    #[test]fn live_credential_selection_and_page_are_read_only_and_revision_bound()->io::Result<()>{
        use ai_ipc::product_credentials::{self as wire,Reply,State,Account};
        let dir=tempfile::tempdir()?;
        let mut v=View::default();v.configure_credentials(dir.path().to_owned());
        assert!(v.action(Panel::Providers,Command::Read).is_some());
        assert!(v.action(Panel::Providers,Command::AuthPropose(4)).is_none());
        let accounts=(1..=wire::PAGE_LIMIT).map(|i|Account{id:"codex".into(),epoch:u64::from(i),
            provider:"codex".into(),billing:"subscription".into(),bound_ms:1,revoked_ms:None}).collect();
        use crate::product_credentials_view::{Snapshot,first,status};
        assert!(v.action(Panel::Providers,Command::CredentialsStatus).is_some());
        assert!(v.action(Panel::Providers,Command::CredentialsCurrent).is_some());
        assert!(v.action(Panel::Providers,Command::CredentialsExact).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsPublished).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsRefresh).is_none());
        assert!(v.action(Panel::Chat,Command::CredentialsStatus).is_none());
        let reply=Reply{version:wire::VERSION,sequence:1,state:State::Suspended as i32,accounts,more:true,..Default::default()};
        v.result=Some((Panel::Providers,Ok(Review::Credentials(Snapshot::new(first(),reply,vec![]).unwrap()))));
        assert!(v.action(Panel::Providers,Command::CredentialsPreviousPage).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsRefresh).is_some());
        assert!(v.action(Panel::Providers,Command::CredentialsNextPage).is_some());
        assert!(v.action(Panel::Providers,Command::Apply).is_none());
        assert!(v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(!v.apply(Panel::Providers,0,Command::ProviderNext).0);
        assert!(v.lines(Panel::Providers,Locale::En).iter().any(|r|r.contains("Selected account (inspection only): codex / 1")));
        assert!(v.action(Panel::Providers,Command::CredentialsOpenCodex).is_none());
        v.navigate(Panel::Providers,Panel::Library);
        assert!(v.provider_selected.is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsNextPage).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsRefresh).is_none());
        let reply=Reply{version:wire::VERSION,sequence:1,state:State::Recovery as i32,..Default::default()};
        v.result=Some((Panel::Providers,Ok(Review::Credentials(Snapshot::new(status(),reply,vec![]).unwrap()))));
        assert!(v.action(Panel::Providers,Command::ProviderNext).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsNextPage).is_none());
        assert!(v.action(Panel::Providers,Command::CredentialsRefresh).is_some());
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
