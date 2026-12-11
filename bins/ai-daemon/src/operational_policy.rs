//! Trusted in-process settings adapter. Restrictions are not grants.
//! Rebuild from the authoritative current policy for each dispatch.
//! No persistence, IPC, browser transport, shell or Git execution here.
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
