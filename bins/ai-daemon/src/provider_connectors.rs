//! F17 consumer of F18's durable typed HTTPS adapter. Distinct from MCP
//! OAuth: a registered API credential is never substituted for OAuth or
//! an arbitrary tools/call. No secret getter or generic endpoint.
use crate::operational_policy::Effective;
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId,
    credential_broker::{self as broker, connector_adapter, connector_https::{Target,HttpsSupervisor},
        host, remote_result, Access, Live, Operation, Node, Job, Limits},
    credential_vault::{OsStore,Purpose,lifecycle::Health},
};
use ai_tool_broker::{Action,Decision,Request,Scope,connectors::{Binding,ConnectorManager,Transport},web_policy::RemotePolicy};
use ai_domain::EvidenceId;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug)]
pub enum Error { Denied, Stale, Expired, Unsupported, Authority(host::Error) }

/// Local UI projection without vault locators, raw provider identifiers or
/// secret material. Presence of an active slot does not grant invocation.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CredentialStatus{
    pub generation:u64,
    pub expires_ms:u64,
    pub health:Health,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AccountStatus{
    pub connector:String,
    pub account:String,
    pub available:bool,
    pub revoked:bool,
    pub credentials:Vec<CredentialStatus>,
}

fn identity(scope:&Scope,binding:&Binding)->Result<AccountKey,Error>{
    if scope.conversation.is_none(){return Err(Error::Denied);}
    if !matches!(binding.key.connector.as_str(),"vercel"|"neon"|"stripe"){
        return Err(Error::Unsupported);
    }
    Ok(AccountKey{owner:scope.owner.clone(),
        provider:ProviderId::parse(&binding.key.connector).map_err(|_|Error::Denied)?,
        account:AccountId::parse(&binding.key.account).map_err(|_|Error::Denied)?})
}
fn installed(manager:&ConnectorManager,binding:&Binding)->Result<AccountKey,Error>{
    if !manager.installed().any(|m|m.connector==binding.key.connector
        &&m.manifest_sha256==binding.manifest_sha256&&m.transport==Transport::RemoteHttp){
        return Err(Error::Stale);
    }
    identity(manager.scope(),binding)
}
fn scope_matches(scope:&Scope,job:&Job)->bool{
    scope.owner==job.scope.owner&&scope.workspace==job.scope.workspace
        &&scope.project==job.scope.project&&scope.conversation.as_ref()==Some(&job.scope.conversation)
}

/// Implement in the principal host, using its authenticated account
/// registry, job/peer authority and verified local egress configuration.
/// No model-supplied observations or consent. The caller holds the
/// shared installation/account fence while invoking these methods.
pub trait Authority:host::Clock{
    fn current(&mut self,scope:&Scope,binding:&Binding,settings_revision:u64)->Result<(),Error>;
    fn observe(&mut self,access:&Access)->Result<Live,Error>;
    fn observe_target(&mut self,access:&Access,target:&Target)->Result<connector_adapter::HostObservation,Error>;
    /// Explicit confirmation of the reviewed exact typed operation,
    /// account, job, resource, cost and limits. Returns a fresh nonce.
    fn confirm(&mut self,review:&broker::Review,target:&Target)->Result<[u8;32],Error>;
    fn completion_evidence(&mut self,access:&Access)->Result<EvidenceId,Error>;
}

/// This inventory also works before tool discovery and after revocation:
/// identity comes from the authenticated registry, not live tool exposure.
pub async fn account_status<B:OsStore>(manager:&ConnectorManager,service:&mut host::Service<B>,
    binding:&Binding,effective:&Effective,authority:&mut impl Authority,warning_ms:u64)
    ->Result<AccountStatus,Error>{
    let account=installed(manager,binding)?;
    authority.current(manager.scope(),binding,effective.revision)?;
    let now=authority.now_ms().map_err(Error::Authority)?;
    let inventory=service.account_inventory(now,&account,warning_ms).await.map_err(Error::Authority)?;
    authority.current(manager.scope(),binding,effective.revision)?;
    if inventory.account!=account{return Err(Error::Stale);}
    Ok(AccountStatus{connector:binding.key.connector.clone(),account:binding.key.account.clone(),
        available:inventory.available,revoked:inventory.revoked,
        credentials:inventory.slots.into_iter().filter(|s|s.slot.purpose==Purpose::Connector)
            .map(|s|CredentialStatus{generation:s.slot.generation,expires_ms:s.slot.expires_ms,health:s.health}).collect()})
}

/// A target comes exclusively from the verified F18 registry. The API
/// read's credential reference is resolved by the durable service, not
/// selected by worker/model input. No OAuth or other-purpose fallback.
pub struct ReadSpec{
    pub job:Job,
    pub peer:Node,
    pub policy_revision:[u8;32],
    pub limits:Limits,
    pub target:Target,
}

fn check_target(scope:&Scope,account:&AccountKey,spec:&ReadSpec)->Result<(),Error>{
    if !scope_matches(scope,&spec.job)||spec.target.account()!=account
        ||spec.target.request().action().connector().provider_id()!=account.provider.as_str()
        ||spec.policy_revision==[0;32]{
        return Err(Error::Denied);
    }
    Ok(())
}
fn fresh(authority:&mut impl Authority,scope:&Scope,binding:&Binding,effective:&Effective,
    access:&Access,previous:&mut u64)->Result<Live,Error>{
    authority.current(scope,binding,effective.revision)?;
    let live=authority.observe(access)?;
    let now=authority.now_ms().map_err(Error::Authority)?;
    if now<*previous||now>=access.job.deadline_ms||live.access!=*access
        ||now<live.observed_ms||now>=live.valid_until_ms{
        return Err(Error::Expired);
    }
    *previous=now;Ok(live)
}

/// Foreground execution with the existing durable review, grant, redeem,
/// supervised launch, terminal settlement and publication gates.
/// The only output is F18's fixed result metadata (not provider data).
/// Dropping the physical supervisor signals stop; unresolved journal
/// holds are retained and never retried automatically.
pub async fn execute_read<B:OsStore>(
    manager:&ConnectorManager,service:Arc<Mutex<host::Service<B>>>,binding:&Binding,
    effective:&Effective,mut remote:RemotePolicy,spec:ReadSpec,authority:&mut impl Authority,
)->Result<Vec<u8>,Error>{
    if !effective.restrictions.credential_operations||!effective.restrictions.remote_network
        ||effective.browser_ceiling.is_none(){return Err(Error::Denied);}
    let scope=manager.scope();
    let account=installed(manager,binding)?;
    check_target(scope,&account,&spec)?;
    effective.restrict_browser(&mut remote,scope,true).map_err(|_|Error::Denied)?;
    let (enabled,domains,budget)=remote.settings(scope,true).map_err(|_|Error::Denied)?;
    if !enabled||!domains.iter().any(|d|d==spec.target.egress_domain())
        ||budget.wire_bytes<spec.target.max_response_bytes()
        ||budget.decoded_bytes<spec.target.max_response_bytes(){
        return Err(Error::Denied);
    }
    // The F18 operation digest binds the typed provider, account, tenant
    // and resource. Require non-denied exact-scope rules as an extra gate;
    // F18's full Access review still requires real consent in every case.
    let fingerprint=spec.target.request().operation().digest();
    for action in [Action::Read,Action::Network,Action::Credential]{
        if effective.policy.decide(&Request{scope:scope.clone(),action,fingerprint})==Decision::Deny{
            return Err(Error::Denied);
        }
    }
    authority.current(scope,binding,effective.revision)?;
    let mut now=authority.now_ms().map_err(Error::Authority)?;
    if now==0||now>=spec.job.deadline_ms{return Err(Error::Expired);}
    let credential={
        let mut service=service.lock().await;
        service.select_credential(now,&account,Purpose::Connector).await.map_err(Error::Authority)?
    };
    let access=Access{node:spec.peer,job:spec.job,credential,
        operation:Operation::Connector(spec.target.request().operation()),
        policy_revision:spec.policy_revision,limits:spec.limits};
    let live=fresh(authority,scope,binding,effective,&access,&mut now)?;
    let ttl=60_000u64.min(access.job.deadline_ms-now).min(live.valid_until_ms-now);
    if ttl==0{return Err(Error::Expired);}
    let review={
        let mut service=service.lock().await;
        service.review(now,access.clone(),&live,live.evidence.clone(),ttl).await.map_err(Error::Authority)?
    };
    let nonce=authority.confirm(&review,&spec.target)?;
    if nonce==[0;32]{return Err(Error::Denied);}
    let live=fresh(authority,scope,binding,effective,&access,&mut now)?;
    if now>=review.expires_ms(){return Err(Error::Expired);}
    let (grant,registry)={
        let mut service=service.lock().await;
        let grant=service.issue(now,review,&live,nonce,true,false).await.map_err(Error::Authority)?;
        (grant,service.stop_registry())
    };
    let observation=authority.observe_target(&access,&spec.target)?;
    let live=fresh(authority,scope,binding,effective,&access,&mut now)?;
    let mut run=HttpsSupervisor::start_registered(service.clone(),authority,grant,spec.peer,&live,
        &observation,spec.target,registry).await.map_err(Error::Authority)?;
    let at=authority.now_ms().map_err(Error::Authority)?;
    let remaining=run.deadline_ms().checked_sub(at).filter(|n|*n>0).ok_or(Error::Expired)?;
    tokio::time::timeout(std::time::Duration::from_millis(remaining),run.collect())
        .await.map_err(|_|Error::Expired)?.map_err(Error::Authority)?;
    let live=fresh(authority,scope,binding,effective,&access,&mut now)?;
    let evidence=authority.completion_evidence(&access)?;
    let pending:remote_result::PendingReceipt=run.finish(authority,&live,evidence).await.map_err(Error::Authority)?;
    let live=fresh(authority,scope,binding,effective,&access,&mut now)?;
    if !pending.matches_grant(&grant)||now>=pending.publication_deadline_ms(){return Err(Error::Expired);}
    let mut service=service.lock().await;
    service.publish(now,pending,spec.peer,&live).await.map_err(Error::Authority)
}


#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_tool_broker::connectors::{AccountKey as ToolAccount,Environment,Manifest};
    use ai_provider_gateway::credential_broker::connector_adapter::ReadAction;

    fn binding(provider:&str,account:&str)->Binding{
        Binding{key:ToolAccount{connector:provider.into(),account:account.into()},
            manifest_sha256:[1;32],target_sha256:[2;32],environment:Environment::Test,policy_revision:1}
    }
    #[test]
    fn exact_installed_provider_and_account_without_tool_observations(){
        let scope=Scope::parse_operator_scope("owner","workspace",None,"chat").unwrap();
        let mut manager=ConnectorManager::new(scope,[3;32]).unwrap();
        let b=binding("stripe","test-account");
        assert!(matches!(installed(&manager,&b),Err(Error::Stale)));
        manager.install_reviewed(Manifest{connector:"stripe".into(),version:"1".into(),
            manifest_sha256:[1;32],transport:Transport::RemoteHttp}).unwrap();
        let account=installed(&manager,&b).unwrap();
        assert_eq!(account.account.as_str(),"test-account");
        let target=Target::new(account.clone(),ReadAction::StripeProduct,"acct_test","prod_test").unwrap();
        assert_eq!(target.account(),&account);
        assert_eq!(target.egress_domain(),"api.stripe.com");
        let other=installed(&manager,&binding("stripe","other-account")).unwrap();
        assert_ne!(target.account(),&other);
        let mut stale=b;stale.manifest_sha256=[4;32];
        assert!(matches!(installed(&manager,&stale),Err(Error::Stale)));
        assert!(matches!(identity(manager.scope(),&binding("clerk","test-account")),Err(Error::Unsupported)));
    }
}
