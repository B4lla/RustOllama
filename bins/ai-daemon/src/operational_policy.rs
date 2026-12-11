//! Trusted in-process settings adapter. Restrictions are not grants.
//! Rebuild from the authoritative current policy for each dispatch.
//! Reads the existing owner DB under its lease. No IPC, browser transport,
//! shell or Git execution here.
use ai_tool_broker::{Action,Policy,Restriction,Rejection,Scope,web_policy::{RemotePolicy,Limits,Error as WebError}};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Settings {
    pub filesystem_writes:bool,
    pub terminal_execution:bool,
    pub local_git_mutation:bool,
    pub remote_network:bool,
    pub credential_operations:bool,
    pub deletion:bool,
    pub installation:bool,
}
impl Settings{
    /// Permissions default to restrictive settings until the host supplies
    /// a reviewed selection. Read still needs a matching base grant.
    pub const RESTRICTIVE:Self=Self{filesystem_writes:false,terminal_execution:false,local_git_mutation:false,
        remote_network:false,credential_operations:false,deletion:false,installation:false};

    /// Ask for every enabled side effect. A disabled action is Deny;
    /// absent or denied underlying rules stay Deny. Git mutation is not
    /// authority for push; the real adapter must enforce local-only and
    /// the product's separate external-effect policies.
    pub fn apply(self,base:Policy,scope:&Scope,host_authorized:bool)->Result<Policy,Rejection>{
        if scope.conversation.is_none(){return Err(Rejection::Denied);}
        let actions=[
            (Action::Write,self.filesystem_writes),(Action::Execute,self.terminal_execution),
            (Action::GitMutation,self.local_git_mutation),(Action::Network,self.remote_network),
            (Action::Credential,self.credential_operations),(Action::Delete,self.deletion),
            (Action::Install,self.installation),
        ];
        let restrictions=actions.into_iter().map(|(action,enabled)|Restriction{
            scope:scope.clone(),action,disabled:!enabled,require_review:enabled
        }).collect();
        base.restrict(scope,restrictions,host_authorized)
    }
    /// The browser's host allowlist and ceilings must already exist.
    /// Do not instantiate a new network policy from settings alone.
    pub fn apply_browser(self,remote:&mut RemotePolicy,scope:&Scope,enabled:bool,domains:Vec<String>,
        limits:Limits,host_authorized:bool)->Result<(),WebError>{
        if enabled&&!self.remote_network{return Err(WebError::Disabled);}
        remote.narrow(scope,enabled&&self.remote_network,domains,limits,host_authorized)
    }
}

use ai_persistence::{Instance,operational_settings as saved};
#[derive(Debug)]
pub enum LoadError{Denied,Store(saved::Error),Policy(Rejection)}
/// A point-in-time restrictive projection. Hold the authenticated host
/// fence and resolve again for each effect; never reuse after a settings
/// or authority revision change. No positive grant or approval here.
pub struct Effective{
    pub revision:u64,pub policy:Policy,pub restrictions:Settings,
    pub terminal_ceiling:Option<(u64,u64)>,pub browser_ceiling:Option<Limits>,
}
pub async fn resolve(db:&Instance,uid:u32,scope:&Scope,base:Policy,host_authorized:bool)->Result<Effective,LoadError>{
    if !host_authorized||scope.conversation.is_none(){return Err(LoadError::Denied);}
    let snapshot=db.operational_settings_for_owner(uid,scope.owner.as_str()).await.map_err(LoadError::Store)?;
    let restrictions=match snapshot.settings{
        None=>Settings::RESTRICTIVE,
        Some(p)=>Settings{filesystem_writes:p.asks(saved::WRITE),terminal_execution:p.asks(saved::EXECUTE),
            local_git_mutation:p.asks(saved::GIT),remote_network:p.asks(saved::NETWORK),
            credential_operations:p.asks(saved::CREDENTIAL),deletion:p.asks(saved::DELETE),installation:p.asks(saved::INSTALL)},
    };
    let policy=restrictions.apply(base,scope,true).map_err(LoadError::Policy)?;
    let terminal_ceiling=snapshot.settings.filter(|p|p.asks(saved::EXECUTE)).map(|p|(p.terminal_ms,p.terminal_bytes));
    let browser_ceiling=snapshot.settings.filter(|p|p.asks(saved::NETWORK)).map(|p|Limits{
        redirects:p.browser_redirects,wire_bytes:p.browser_wire,decoded_bytes:p.browser_decoded});
    Ok(Effective{revision:snapshot.revision,policy,restrictions,terminal_ceiling,browser_ceiling})
}
impl Effective{
    /// Intersect saved budgets with the already-authorized network policy.
    /// No domains are persisted here and no policy is ever enabled.
    pub fn restrict_browser(&self,remote:&mut RemotePolicy,scope:&Scope,host_authorized:bool)->Result<(),WebError>{
        let(enabled,domains,limits)=remote.settings(scope,host_authorized)?;
        let domains=domains.to_vec();
        let ceiling=self.browser_ceiling.unwrap_or(limits);
        remote.narrow(scope,enabled&&self.browser_ceiling.is_some(),domains,Limits{
            redirects:limits.redirects.min(ceiling.redirects),wire_bytes:limits.wire_bytes.min(ceiling.wire_bytes),
            decoded_bytes:limits.decoded_bytes.min(ceiling.decoded_bytes)},host_authorized)
    }
}
