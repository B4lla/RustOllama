//! Principal-local projection for the F13 canonical dispatcher backend.
//! Ported the reviewed identity portion of #13 onto the exact F01/F18
//! ProductCredentials pair. No registration, grants, secret reads or I/O.
//! The caller owns an authenticated actor and reviewed tool/session mapping.
use ai_persistence::{CatalogKey,ConnectorEnvironment,DispatchIdentity,Instance,ToolAction};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,credential_broker::{
    CredentialRef,host::{Clock,Service,SystemClock}},credential_vault::{OsStore,Purpose}};
use ai_tool_broker::{Action,connectors::{Environment,invocation::dispatcher::{
    Intent,JournalError,f01::Projection,mcp::Session}}};

type Result<T>=std::result::Result<T,JournalError>;

fn environment(e:Environment)->ConnectorEnvironment{
    match e{Environment::Development=>ConnectorEnvironment::Development,
        Environment::Test=>ConnectorEnvironment::Test,Environment::Production=>ConnectorEnvironment::Production}
}
fn credential_ref(c:&CredentialRef)->String{
    use std::fmt::Write as _;
    let mut s=String::from("cred_");
    for b in c.id{let _=write!(&mut s,"{b:02x}");}s
}
fn id(s:&str)->bool{
    !s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))
}
fn now(floor:u64,deadline:u64)->Result<u64>{
    let at=SystemClock.now_ms().map_err(|_|JournalError)?;
    if at<floor||at>=deadline{return Err(JournalError);}Ok(at)
}
/// Derive the exact Projection used by F01Journal, not an independent
/// approval or permission. The reviewed catalog identity is a host-owned
/// observation, not an incoming model selector. A changed identity
/// requires remount and new review.
pub(crate) async fn project<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut Service<B>,intent:&Intent,session:&Session,
    catalog:&CatalogKey,tool_id:&str,reviewed:&DispatchIdentity,actor_ref:&str,
)->Result<Projection>{
    let b=&session.binding;let scope=&intent.scope;
    let deadline=intent.approval_expires_ms.min(intent.review.deadline_ms);
    let at=now(intent.approval_issued_ms,deadline)?;
    if scope.project.is_none()||scope.conversation.is_none()||intent.review.request.scope!=*scope
        ||intent.review.request.action!=Action::Read||intent.permission_revision==0
        ||intent.key.connector!=b.key.connector||intent.key.account!=b.key.account
        ||intent.target_sha256!=b.target_sha256||b.policy_revision==0
        ||session.incarnation==[0;32]||!matches!(session.protocol_revision.as_str(),"2025-06-18"|"2025-11-25"|"2026-07-28")
        ||catalog.account.account!=b.key.account||catalog.account.epoch==0
        ||catalog.revision==0||!id(tool_id)||!id(actor_ref)
        ||!matches!(b.key.connector.as_str(),"vercel"|"neon"|"stripe"){
        return Err(JournalError);
    }
    db.verify_live_tool_scope(uid,scope).await.map_err(|_|JournalError)?;
    let run=db.run_session(uid,&intent.run).await.map_err(|_|JournalError)?.ok_or(JournalError)?;
    let project=run.project.ok_or(JournalError)?;
    if project.workspace!=scope.workspace||Some(&project.project)!=scope.project.as_ref()
        ||Some(&run.conversation)!=scope.conversation.as_ref(){
        return Err(JournalError);
    }
    if !db.connector_dispatch_clear(uid,scope).await.map_err(|_|JournalError)?{
        return Err(JournalError);
    }
    let identity=db.connector_dispatch_identity(uid,&run.session,catalog,tool_id,intent.target_sha256,at)
        .await.map_err(|_|JournalError)?;
    if &identity!=reviewed||identity.manifest_hash!=b.manifest_sha256
        ||identity.manifest_version!=intent.key.version||identity.schema_hash!=intent.review.schema_sha256
        ||identity.action!=ToolAction::Read||identity.spec.environment!=environment(b.environment)
        ||identity.workspace_revision.is_none_or(|v|v==[0;32])||identity.spec.catalog!=*catalog
        ||identity.spec.activation_version==0||identity.spec.exposure_version==0||identity.expires_ms<=at{
        return Err(JournalError);
    }
    let account=AccountKey{owner:scope.owner.clone(),provider:ProviderId::parse(&b.key.connector).map_err(|_|JournalError)?,
        account:AccountId::parse(&b.key.account).map_err(|_|JournalError)?};
    let checked=now(at,deadline.min(identity.expires_ms))?;
    let credential=broker.select_credential(checked,&account,Purpose::Connector).await.map_err(|_|JournalError)?;
    if identity.credential_ref!=credential_ref(&credential){return Err(JournalError);}
    // No implicit account switch or cache trust after F18 observation.
    let fresh=now(checked,deadline.min(identity.expires_ms))?;
    db.verify_live_tool_scope(uid,scope).await.map_err(|_|JournalError)?;
    let actual=db.connector_dispatch_identity(uid,&run.session,catalog,tool_id,intent.target_sha256,fresh)
        .await.map_err(|_|JournalError)?;
    if actual!=identity||!db.connector_dispatch_clear(uid,scope).await.map_err(|_|JournalError)?{
        return Err(JournalError);
    }
    let end=now(fresh,deadline.min(identity.expires_ms))?;
    let again=broker.select_credential(end,&account,Purpose::Connector).await.map_err(|_|JournalError)?;
    if again!=credential{return Err(JournalError);}
    now(end,deadline.min(identity.expires_ms))?;
    Ok(Projection{scope:scope.clone(),run:intent.run.clone(),session:run.session,binding:b.clone(),
        installation_id:catalog.account.installation.clone(),account_id:catalog.account.account.clone(),
        account_epoch:catalog.account.epoch,catalog_no:catalog.revision,activation_version:identity.spec.activation_version,
        exposure_version:identity.spec.exposure_version,tool_id:tool_id.into(),policy_hash:identity.policy_hash,
        workspace_revision:identity.workspace_revision,permission_revision:intent.permission_revision,actor_ref:actor_ref.into()})
}

/// F13 canonical dispatcher, gated until a concrete authenticated OAuth/SDK
/// producer is mounted. No default fake authority or separate persistence.
#[cfg(feature="linux-mcp-supervisor")]
pub mod resident;
