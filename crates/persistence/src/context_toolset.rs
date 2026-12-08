//! Exact session exposure selection over explicitly supplied catalogs.
//! Metadata and schema verification only; not a tool grant or adapter.
use crate::{Instance,PreferenceScope,Result,StoreError,CatalogKey,CatalogTool,ToolAction,ExposureMode};
use crate::cas_metadata::{valid_id,decode_hash,valid_hash};
use crate::scheduled_jobs::{int,uint,owner};
use ai_domain::SessionId;
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;

const MAX_CATALOGS:usize=16;
const MAX_TOOLS:usize=256;
const MAX_SCHEMA_BYTES:usize=64*1024;
const MAX_TOTAL_SCHEMA_BYTES:usize=1024*1024;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ContextTool{
    pub catalog:CatalogKey,
    pub tool:CatalogTool,
    pub exposure_version:u64,
    pub mode:ExposureMode,
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct CatalogIdentity{
    key:CatalogKey,
    activation:u64,
    installation_revision:u64,
    hash:[u8;32],
    expires_ms:u64,
}
/// Query and identity are retained in memory only, no Debug or serialization.
pub struct ContextToolset{
    uid:u32,
    owner_id:String,
    session:SessionId,
    catalogs:Vec<CatalogKey>,
    identities:Vec<CatalogIdentity>,
    query:Option<String>,
    max_tools:usize,
    observed_ms:u64,
    tools:Vec<ContextTool>,
    omitted:usize,
    fingerprint:[u8;32],
}
impl ContextToolset{
    pub fn tools(&self)->&[ContextTool]{&self.tools}
    pub fn omitted_on_demand(&self)->usize{self.omitted}
    pub fn fingerprint(&self)->[u8;32]{self.fingerprint}
}
/// Verified JSON object bytes only. No tool definition execution, remote
/// reference resolution, arguments validation or permission inference.
pub struct ContextToolSchema<'a>{
    pub tool:&'a ContextTool,
    pub schema:&'a str,
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn key_order(k:&CatalogKey)->(&str,&str,u64,u64){(&k.account.installation,&k.account.account,k.account.epoch,k.revision)}
fn hash_key(h:&mut Sha256,k:&CatalogKey){
    field(h,k.account.installation.as_bytes());field(h,k.account.account.as_bytes());
    h.update(k.account.epoch.to_le_bytes());h.update(k.revision.to_le_bytes());
}
fn fingerprint(owner:&str,session:&SessionId,catalogs:&[CatalogIdentity],tools:&[ContextTool])->[u8;32]{
    let mut h=Sha256::new();field(&mut h,b"ai-context-toolset-v1");field(&mut h,owner.as_bytes());field(&mut h,session.as_str().as_bytes());
    h.update((catalogs.len() as u64).to_le_bytes());
    for c in catalogs{hash_key(&mut h,&c.key);h.update(c.activation.to_le_bytes());h.update(c.installation_revision.to_le_bytes());h.update(c.hash);h.update(c.expires_ms.to_le_bytes());}
    h.update((tools.len() as u64).to_le_bytes());
    for t in tools{
        hash_key(&mut h,&t.catalog);field(&mut h,t.tool.id.as_bytes());h.update(t.tool.schema_hash);field(&mut h,t.tool.action.as_str().as_bytes());
        h.update(t.exposure_version.to_le_bytes());h.update([if t.mode==ExposureMode::AlwaysExposed{1}else{2}]);
    }
    h.finalize().into()
}
impl Instance{
    /// Explicit catalogs only, exact session exposure (no implicit enablement
    /// from ancestor scopes). Always-exposed tools are mandatory; on-demand
    /// tools match literal case-insensitive ID substrings. Off/absent tools are
    /// never surfaced. No descriptions available in v21. No authority claim.
    pub async fn select_context_toolset(&self,uid:u32,session:&SessionId,catalogs:&[CatalogKey],query:Option<&str>,max_tools:usize,now:u64)->Result<ContextToolset>{
        if catalogs.len()>MAX_CATALOGS||!(1..=MAX_TOOLS).contains(&max_tools)
            ||query.is_some_and(|q|q.trim().is_empty()||q.len()>128||q.chars().any(char::is_control)){
            return Err(StoreError::ExtensionTransition);
        }
        let mut keys=catalogs.to_vec();keys.sort_by(|a,b|key_order(a).cmp(&key_order(b)));
        let mut unique=BTreeSet::new();
        for k in &keys{
            if !valid_id(&k.account.installation)||!valid_id(&k.account.account)||k.account.epoch==0||k.revision==0||!unique.insert((&k.account.installation,&k.account.account)){
                return Err(StoreError::ExtensionTransition);
            }
        }
        drop(unique);
        let query=query.map(str::to_lowercase);
        let scope=PreferenceScope::Session(session.clone());
        let mut tx=self.pool.begin().await?;let owner_id=owner(&mut tx,uid,&scope).await?;let at=int(now)?;
        let mut identities=Vec::new();let mut always=Vec::new();let mut demand=Vec::new();
        for k in &keys{
            let a=&k.account;let epoch=int(a.epoch)?;let rev=int(k.revision)?;
            let row:Option<(i64,i64,Vec<u8>,i64)>=sqlx::query_as(
                "SELECT c.installation_revision,v.version_no,c.catalog_hash,c.expires_ms FROM connector_catalog_revision c JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_activation v ON v.owner_id=i.owner_id AND v.installation_id=i.installation_id AND v.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=i.owner_id AND p.installation_id=i.installation_id) JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id JOIN owner_preference_scope target ON target.owner_id=i.owner_id AND target.kind=3 AND target.id=?1 WHERE c.owner_id=?2 AND c.installation_id=?3 AND c.account_id=?4 AND c.epoch=?5 AND c.catalog_no=?6 AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch) AND source.live=1 AND target.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND a.revoked_ms IS NULL AND a.bound_ms<=?7 AND z.sealed_ms<=?7 AND c.expires_ms>?7 AND v.recorded_ms<=?7 AND c.installation_revision=x.revision_no")
                .bind(session.as_str()).bind(&owner_id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(at).fetch_optional(&mut *tx).await?;
            let (inst,activation,hash,expires)=row.ok_or(StoreError::ExtensionTransition)?;
            let hash=decode_hash(hash)?;if !valid_hash(&hash)||inst<=0||activation<=0{return Err(StoreError::Integrity);}
            identities.push(CatalogIdentity{key:k.clone(),activation:uint(activation)?,installation_revision:uint(inst)?,hash,expires_ms:uint(expires)?});
            let rows:Vec<(String,Vec<u8>,String,i64,String,i64)>=sqlx::query_as(
                "SELECT t.tool_id,t.schema_hash,t.action,e.version_no,e.mode,e.recorded_ms FROM connector_tool t JOIN tool_exposure_revision e USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id) WHERE t.owner_id=?1 AND t.installation_id=?2 AND t.account_id=?3 AND t.epoch=?4 AND t.catalog_no=?5 AND e.scope_kind=3 AND e.scope_id=?6 AND e.version_no=(SELECT max(p.version_no) FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id) ORDER BY t.tool_id LIMIT 257")
                .bind(&owner_id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(session.as_str()).fetch_all(&mut *tx).await?;
            if rows.len()>256{return Err(StoreError::Integrity);}
            for (id,hash,action,version,mode,recorded) in rows{
                if recorded>at{return Err(StoreError::ExtensionTransition);}
                if !valid_id(&id)||version<=0{return Err(StoreError::Integrity);}
                let mode=match mode.as_str(){"off"=>continue,"on_demand"=>ExposureMode::OnDemand,"always_exposed"=>ExposureMode::AlwaysExposed,_=>return Err(StoreError::Integrity)};
                let hash=decode_hash(hash)?;
                let matches=query.as_ref().is_some_and(|q|id.to_lowercase().contains(q.as_str()));
                let item=ContextTool{catalog:k.clone(),tool:CatalogTool{id,schema_hash:hash,action:ToolAction::parse(&action)?},exposure_version:uint(version)?,mode};
                if mode==ExposureMode::AlwaysExposed{always.push(item);}else if matches{demand.push(item);}
            }
        }
        tx.commit().await?;
        if always.len()>max_tools{return Err(StoreError::CasLimit);}
        let room=max_tools-always.len();let omitted=demand.len().saturating_sub(room);
        always.extend(demand.into_iter().take(room));
        let fingerprint=fingerprint(&owner_id,session,&identities,&always);
        Ok(ContextToolset{uid,owner_id,session:session.clone(),catalogs:keys,identities,query,max_tools,observed_ms:now,tools:always,omitted,fingerprint})
    }

    /// Recompute exact exposure selection and validate every caller-supplied
    /// schema before returning any. No silent dropping of mandatory schemas,
    /// no automatic remote fetch, no permission to invoke or export.
    pub async fn materialize_context_toolset<'a>(&self,uid:u32,session:&SessionId,selection:&'a ContextToolset,bodies:&[&'a str],max_bytes:usize,now:u64)->Result<Vec<ContextToolSchema<'a>>>{
        if uid!=selection.uid||session!=&selection.session||now<selection.observed_ms||bodies.len()!=selection.tools.len()||max_bytes==0||max_bytes>MAX_TOTAL_SCHEMA_BYTES{
            return Err(StoreError::ExtensionTransition);
        }
        let current=self.select_context_toolset(uid,session,&selection.catalogs,selection.query.as_deref(),selection.max_tools,now).await?;
        if current.owner_id!=selection.owner_id||current.identities!=selection.identities||current.tools!=selection.tools||current.omitted!=selection.omitted||current.fingerprint!=selection.fingerprint{
            return Err(StoreError::ExtensionTransition);
        }
        let mut total=0usize;let mut result=Vec::with_capacity(bodies.len());
        for (tool,body) in selection.tools.iter().zip(bodies.iter().copied()){
            total=total.checked_add(body.len()).ok_or(StoreError::CasLimit)?;
            if body.is_empty()||body.len()>MAX_SCHEMA_BYTES||total>max_bytes{return Err(StoreError::CasLimit);}
            let hash:[u8;32]=Sha256::digest(body.as_bytes()).into();
            if hash!=tool.tool.schema_hash{return Err(StoreError::ExtensionTransition);}
            let value:serde_json::Value=serde_json::from_str(body).map_err(|_|StoreError::ExtensionTransition)?;
            if !value.is_object(){return Err(StoreError::ExtensionTransition);}
            result.push(ContextToolSchema{tool,schema:body});
        }
        Ok(result)
    }
}
