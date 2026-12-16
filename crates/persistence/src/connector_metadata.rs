//! Offline connector account/catalog declarations. No OAuth, credentials,
//! network, MCP processes, schema execution or effective tool exposure.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::extension_metadata::{installation, version_after};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError, ToolAction};
use std::collections::BTreeSet;
#[cfg(feature="credential-mcp-oauth")]
use ai_domain::SessionId;
#[cfg(feature="credential-mcp-oauth")]
use ai_tool_broker::Scope;
use sqlx::{Sqlite,Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorEnvironment {
    Development,
    Test,
    Production,
}
impl ConnectorEnvironment {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Test => "test",
            Self::Production => "production",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorAccountKey {
    pub installation: String,
    pub account: String,
    pub epoch: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogKey {
    pub account: ConnectorAccountKey,
    pub revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTool {
    pub id: String,
    pub schema_hash: [u8; 32],
    pub action: ToolAction,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDraft {
    pub installation_revision: u64,
    pub hash: [u8; 32],
    pub expires_ms: u64,
    pub tools: Vec<CatalogTool>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSnapshot {
    pub key: CatalogKey,
    pub installation_revision: u64,
    pub hash: [u8; 32],
    pub expires_ms: u64,
    pub tools: Vec<CatalogTool>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposureMode {
    Off,
    OnDemand,
    AlwaysExposed,
}
impl ExposureMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::OnDemand => "on_demand",
            Self::AlwaysExposed => "always_exposed",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "off" => Ok(Self::Off),
            "on_demand" => Ok(Self::OnDemand),
            "always_exposed" => Ok(Self::AlwaysExposed),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposureSelection {
    pub version: u64,
    pub mode: ExposureMode,
}
/// Persisted marketplace metadata only. Reviewed does not mean OAuth is
/// connected, F18 is healthy, or a tool has execution permission.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ConnectorCatalogState { Missing, Reviewed, Expired, Stale, Disabled, Revoked }
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ConnectorAccountSummary {
    pub key:ConnectorAccountKey,
    pub environment:ConnectorEnvironment,
    pub bound_ms:u64,
    pub revoked_ms:Option<u64>,
    pub catalog_revision:u64,
    pub catalog_expires_ms:Option<u64>,
    pub catalog_state:ConnectorCatalogState,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ConnectorAccountPage {
    pub records:Vec<ConnectorAccountSummary>,
    pub next:Option<String>,
}
async fn set_exposure_on(tx:&mut Transaction<'_,Sqlite>,owner:&str,scope:&PreferenceScope,
    k:&CatalogKey,tool:&str,expected:u64,mode:ExposureMode,now:u64)->Result<u64>{
    if !key_ok(&k.account)||k.revision==0||!valid_id(tool){return Err(StoreError::ExtensionTransition);}
        let (kind, id) = scope.parts();
        let a = &k.account;
        let epoch = int(a.epoch)?;
        let rev = int(k.revision)?;
        let at = int(now)?;
        let row:Option<(i64,i64)>=sqlx::query_as("SELECT version_no,recorded_ms FROM tool_exposure_revision WHERE owner_id=? AND scope_kind=? AND scope_id=? AND installation_id=? AND account_id=? AND epoch=? AND catalog_no=? AND tool_id=? ORDER BY version_no DESC LIMIT 1")
            .bind(owner).bind(kind).bind(id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(tool).fetch_optional(&mut **tx).await?;
        let next = version_after(row.map_or(0, |r| r.0), expected)?;
        if row.is_some_and(|r| r.1 > at) {
            return Err(StoreError::ExtensionTransition);
        }
        // Ensure installation scope is still live; v21 ancestry alone is not enough.
        let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM extension_installation i JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id WHERE i.owner_id=? AND i.installation_id=? AND s.live=1)")
            .bind(owner).bind(&a.installation).fetch_one(&mut **tx).await?;
        if live != 1 {
            return Err(StoreError::ExtensionTransition);
        }
        sqlx::query("INSERT INTO tool_exposure_revision VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(owner)
            .bind(kind)
            .bind(id)
            .bind(&a.installation)
            .bind(&a.account)
            .bind(epoch)
            .bind(rev)
            .bind(tool)
            .bind(next)
            .bind(mode.as_str())
            .bind(at)
            .execute(&mut **tx)
            .await?;
    uint(next)
}

fn key_ok(k: &ConnectorAccountKey) -> bool {
    valid_id(&k.installation) && valid_id(&k.account) && k.epoch > 0
}

impl Instance {
    /// Opaque vault reference only. The caller must not supply a credential.
    pub async fn record_connector_account(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        inst: &str,
        account: &str,
        expected_epoch: u64,
        environment: ConnectorEnvironment,
        vault_ref: &str,
        now: u64,
    ) -> Result<ConnectorAccountKey> {
        if !valid_id(account) || !valid_id(vault_ref) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, inst).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(epoch),0) FROM connector_account WHERE owner_id=? AND installation_id=? AND account_id=?")
            .bind(&owner).bind(inst).bind(account).fetch_one(&mut *tx).await?;
        let next = version_after(current, expected_epoch)?;
        sqlx::query("INSERT INTO connector_account(owner_id,installation_id,account_id,epoch,environment,credential_ref,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(inst).bind(account).bind(next).bind(environment.as_str()).bind(vault_ref).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(ConnectorAccountKey {
            installation: inst.into(),
            account: account.into(),
            epoch: uint(next)?,
        })
    }
    pub async fn revoke_connector_account(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        k: &ConnectorAccountKey,
        now: u64,
    ) -> Result<()> {
        if !key_ok(k) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, &k.installation).await?;
        let n=sqlx::query("UPDATE connector_account SET revoked_ms=? WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=? AND revoked_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(&k.installation).bind(&k.account).bind(int(k.epoch)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ExtensionTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Account epoch, expected head and installation revision are checked.
    /// The catalog, tool descriptors and seal commit atomically.
    pub async fn append_connector_catalog(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        k: &ConnectorAccountKey,
        expected: u64,
        d: &CatalogDraft,
        now: u64,
    ) -> Result<CatalogKey> {
        if !key_ok(k)
            || d.installation_revision == 0
            || !valid_hash(&d.hash)
            || d.expires_ms <= now
            || d.tools.len() > 256
            || d.tools
                .iter()
                .any(|t| !valid_id(&t.id) || !valid_hash(&t.schema_hash))
            || d.tools.iter().map(|t| &t.id).collect::<BTreeSet<_>>().len() != d.tools.len()
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, &k.installation).await?;
        let epoch = int(k.epoch)?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(catalog_no),0) FROM connector_catalog_revision WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=?")
            .bind(&owner).bind(&k.installation).bind(&k.account).bind(epoch).fetch_one(&mut *tx).await?;
        let next = version_after(current, expected)?;
        let at = int(now)?;
        sqlx::query("INSERT INTO connector_catalog_revision VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&k.installation)
            .bind(&k.account)
            .bind(epoch)
            .bind(next)
            .bind(int(d.installation_revision)?)
            .bind(d.hash.as_slice())
            .bind(at)
            .bind(int(d.expires_ms)?)
            .execute(&mut *tx)
            .await?;
        for t in &d.tools {
            sqlx::query("INSERT INTO connector_tool VALUES(?,?,?,?,?,?,?,?)")
                .bind(&owner)
                .bind(&k.installation)
                .bind(&k.account)
                .bind(epoch)
                .bind(next)
                .bind(&t.id)
                .bind(t.schema_hash.as_slice())
                .bind(t.action.as_str())
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO connector_catalog_seal VALUES(?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&k.installation)
            .bind(&k.account)
            .bind(epoch)
            .bind(next)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(CatalogKey {
            account: k.clone(),
            revision: uint(next)?,
        })
    }
    /// Exact installation scope. Latest sealed, live epoch, active version,
    /// TTL and clock lower bound are all checked. Never fall back.
    pub async fn list_connector_accounts(&self,uid:u32,scope:&PreferenceScope,inst:&str,
        after:Option<&str>,limit:u32,now:u64)->Result<ConnectorAccountPage>{
        if matches!(scope,PreferenceScope::Session(_))||!valid_id(inst)
            ||after.is_some_and(|s|!valid_id(s))||!(1..=64).contains(&limit){
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx=self.pool.begin().await?;
        let principal=owner(&mut tx,uid,scope).await?;
        let (kind,id)=scope.parts();let at=int(now)?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM extension_installation
            WHERE owner_id=? AND installation_id=? AND scope_kind=? AND scope_id=?
            AND kind IN ('connector','mcp') AND created_ms<=?)")
            .bind(&principal).bind(inst).bind(kind).bind(id).bind(at).fetch_one(&mut *tx).await?;
        if exists!=1{return Err(StoreError::ExtensionTransition);}
        type Row=(String,i64,String,i64,Option<i64>,Option<i64>,Option<i64>,
            Option<i64>,Option<i64>,Option<i64>,Option<i64>,Option<i64>,Option<i64>,Option<i64>);
        let rows:Vec<Row>=sqlx::query_as("SELECT a.account_id,a.epoch,a.environment,a.bound_ms,a.revoked_ms,
            i.retired_ms,v.revision_no,v.recorded_ms,c.catalog_no,c.installation_revision,
            c.observed_ms,c.expires_ms,z.sealed_ms,m.reviewed_ms
            FROM connector_account a JOIN extension_installation i USING(owner_id,installation_id)
            LEFT JOIN extension_activation v ON v.owner_id=i.owner_id AND v.installation_id=i.installation_id
              AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q
                WHERE q.owner_id=i.owner_id AND q.installation_id=i.installation_id)
            LEFT JOIN extension_revision m ON m.owner_id=v.owner_id AND m.installation_id=v.installation_id
              AND m.revision_no=v.revision_no
            LEFT JOIN connector_catalog_revision c ON c.owner_id=a.owner_id AND c.installation_id=a.installation_id
              AND c.account_id=a.account_id AND c.epoch=a.epoch
              AND c.catalog_no=(SELECT max(q.catalog_no) FROM connector_catalog_revision q
                WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id
                AND q.account_id=a.account_id AND q.epoch=a.epoch)
            LEFT JOIN connector_catalog_seal z ON z.owner_id=c.owner_id AND z.installation_id=c.installation_id
              AND z.account_id=c.account_id AND z.epoch=c.epoch AND z.catalog_no=c.catalog_no
            WHERE a.owner_id=? AND a.installation_id=? AND i.scope_kind=? AND i.scope_id=?
              AND a.account_id>? AND a.epoch=(SELECT max(q.epoch) FROM connector_account q
                WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id AND q.account_id=a.account_id)
            ORDER BY a.account_id LIMIT ?")
            .bind(&principal).bind(inst).bind(kind).bind(id).bind(after.unwrap_or(""))
            .bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records=Vec::new();
        for (account,epoch,environment,bound,revoked,retired,active,activated,
            revision,catalog_install,observed,expires,sealed,reviewed) in rows{
            if !valid_id(&account)||epoch<=0||bound>at||revoked.is_some_and(|t|t>at)
                ||retired.is_some_and(|t|t>at){return Err(StoreError::AuthorityTransition);}
            let environment=match environment.as_str(){
                "development"=>ConnectorEnvironment::Development,
                "test"=>ConnectorEnvironment::Test,
                "production"=>ConnectorEnvironment::Production,
                _=>return Err(StoreError::Integrity),
            };
            let state=if revoked.is_some(){ConnectorCatalogState::Revoked}
                else if retired.is_some()||active.is_none(){ConnectorCatalogState::Disabled}
                else if activated.is_none_or(|t|t>at)||reviewed.is_none_or(|t|t>at){
                    ConnectorCatalogState::Stale
                }else if revision.is_none(){ConnectorCatalogState::Missing}
                else if catalog_install!=active||sealed.is_none_or(|t|t>at)
                    ||observed.is_none_or(|t|t>at||activated.is_some_and(|a|t<a)){
                    ConnectorCatalogState::Stale
                }else if expires.is_none_or(|t|t<=at){ConnectorCatalogState::Expired}
                else{ConnectorCatalogState::Reviewed};
            records.push(ConnectorAccountSummary{key:ConnectorAccountKey{
                installation:inst.into(),account,epoch:uint(epoch)?},environment,
                bound_ms:uint(bound)?,revoked_ms:revoked.map(uint).transpose()?,
                catalog_revision:revision.map(uint).transpose()?.unwrap_or(0),
                catalog_expires_ms:expires.map(uint).transpose()?,catalog_state:state});
        }
        let next=if records.len()>limit as usize{
            records.truncate(limit as usize);
            records.last().map(|r|r.key.account.clone())
        }else{None};
        tx.commit().await?;Ok(ConnectorAccountPage{records,next})
    }
    pub async fn read_connector_catalog(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        k: &ConnectorAccountKey,
        now: u64,
    ) -> Result<Option<CatalogSnapshot>> {
        if !key_ok(k) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row:Option<(i64,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT c.catalog_no,c.installation_revision,c.catalog_hash,c.expires_ms FROM connector_catalog_revision c JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_activation v ON v.owner_id=i.owner_id AND v.installation_id=i.installation_id AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q WHERE q.owner_id=i.owner_id AND q.installation_id=i.installation_id) JOIN extension_revision m ON m.owner_id=v.owner_id AND m.installation_id=v.installation_id AND m.revision_no=v.revision_no WHERE c.owner_id=?1 AND c.installation_id=?2 AND c.account_id=?3 AND c.epoch=?4 AND i.scope_kind=?5 AND i.scope_id=?6 AND a.revoked_ms IS NULL AND a.bound_ms<=?7 AND z.sealed_ms<=?7 AND c.observed_ms<=?7 AND c.observed_ms>=v.recorded_ms AND v.recorded_ms<=?7 AND m.reviewed_ms<=?7 AND i.retired_ms IS NULL AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id AND q.account_id=a.account_id) AND c.expires_ms>?7 AND c.installation_revision=x.revision_no AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch)")
            .bind(&owner).bind(&k.installation).bind(&k.account).bind(int(k.epoch)?).bind(kind).bind(id).bind(int(now)?).fetch_optional(&mut *tx).await?;
        let Some((rev, inst_rev, hash, expires)) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let rows:Vec<(String,Vec<u8>,String)>=sqlx::query_as("SELECT tool_id,schema_hash,action FROM connector_tool WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=? AND catalog_no=? ORDER BY tool_id LIMIT 257")
            .bind(&owner).bind(&k.installation).bind(&k.account).bind(int(k.epoch)?).bind(rev).fetch_all(&mut *tx).await?;
        if rows.len() > 256 {
            return Err(StoreError::Integrity);
        }
        let mut tools = Vec::new();
        for (id, hash, action) in rows {
            if !valid_id(&id) {
                return Err(StoreError::Integrity);
            }
            tools.push(CatalogTool {
                id,
                schema_hash: decode_hash(hash)?,
                action: ToolAction::parse(&action)?,
            });
        }
        tx.commit().await?;
        Ok(Some(CatalogSnapshot {
            key: CatalogKey {
                account: k.clone(),
                revision: uint(rev)?,
            },
            installation_revision: uint(inst_rev)?,
            hash: decode_hash(hash)?,
            expires_ms: uint(expires)?,
            tools,
        }))
    }
    /// Selection only; the database also checks scope ancestry and freshness.
    pub async fn set_tool_exposure(
        &self,uid:u32,scope:&PreferenceScope,k:&CatalogKey,tool:&str,expected:u64,mode:ExposureMode,now:u64
    )->Result<u64>{
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid,scope).await?;
        let next=set_exposure_on(&mut tx,&owner,scope,k,tool,expected,mode,now).await?;
        tx.commit().await?;Ok(next)
    }
    pub async fn current_tool_exposure(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        k: &CatalogKey,
        tool: &str,
        now: u64,
    ) -> Result<Option<ExposureSelection>> {
        if !key_ok(&k.account) || k.revision == 0 || !valid_id(tool) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let a = &k.account;
        let row:Option<(i64,String)>=sqlx::query_as("SELECT e.version_no,e.mode FROM tool_exposure_revision e JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_activation v ON v.owner_id=i.owner_id AND v.installation_id=i.installation_id AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q WHERE q.owner_id=i.owner_id AND q.installation_id=i.installation_id) JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id JOIN owner_preference_scope target ON target.owner_id=e.owner_id AND target.kind=e.scope_kind AND target.id=e.scope_id WHERE e.owner_id=?1 AND e.scope_kind=?2 AND e.scope_id=?3 AND e.installation_id=?4 AND e.account_id=?5 AND e.epoch=?6 AND e.catalog_no=?7 AND e.tool_id=?8 AND e.recorded_ms<=?9 AND source.live=1 AND target.live=1 AND i.retired_ms IS NULL AND v.revision_no=c.installation_revision AND v.recorded_ms<=?9 AND c.observed_ms>=v.recorded_ms AND c.observed_ms<=?9 AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id AND q.account_id=a.account_id) AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND a.revoked_ms IS NULL AND a.bound_ms<=?9 AND z.sealed_ms<=?9 AND c.expires_ms>?9 AND c.installation_revision=x.revision_no AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch) AND e.version_no=(SELECT max(p.version_no) FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id)")
            .bind(&owner).bind(kind).bind(id).bind(&a.installation).bind(&a.account).bind(int(a.epoch)?).bind(int(k.revision)?).bind(tool).bind(int(now)?).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(v, m)| {
                Ok::<_, StoreError>(ExposureSelection {
                    version: uint(v)?,
                    mode: ExposureMode::parse(&m)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
}

/// Shared check for preview and atomic F01 publication after F18 creation.
/// No vault bytes, provider token, or new migration.
#[cfg(feature="credential-mcp-oauth")]
async fn broker_context_on(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,
    session:&SessionId,conversation:&Scope,inst:&str,account:&str,epoch:u64,
    manifest:[u8;32],now:u64)->Result<String>{
    if !valid_id(account)||!valid_hash(&manifest)||epoch==0||conversation.conversation.is_none()||conversation.project.is_none(){
        return Err(StoreError::ExtensionTransition);
    }
    let principal=owner(tx,uid,scope).await?;
    if principal!=conversation.owner.as_str(){return Err(StoreError::OwnerBinding);}
    installation(tx,&principal,scope,inst).await?;
    let chat=conversation.conversation.as_ref().ok_or(StoreError::InvalidScope)?;
    let (kind,id)=scope.parts();
    let at=int(now)?;
    let live:i64=sqlx::query_scalar("SELECT EXISTS(
        SELECT 1 FROM extension_installation x
        JOIN extension_current_revision c USING(owner_id,installation_id)
        JOIN extension_revision m USING(owner_id,installation_id,revision_no)
        JOIN extension_activation v ON v.owner_id=x.owner_id AND v.installation_id=x.installation_id
           AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q
             WHERE q.owner_id=x.owner_id AND q.installation_id=x.installation_id)
        JOIN cas_ref cr ON cr.owner_id=m.owner_id AND cr.scope_kind=m.scope_kind
           AND cr.scope_id=m.scope_id AND cr.namespace=m.namespace
           AND cr.object_id=m.manifest_ref AND cr.blob_hash=m.manifest_hash
        JOIN owner_preference_scope s ON s.owner_id=x.owner_id AND s.kind=3 AND s.id=?
        JOIN conversation_session cs ON cs.owner_id=s.owner_id AND cs.session_id=s.id
        WHERE x.owner_id=? AND x.installation_id=? AND x.scope_kind=? AND x.scope_id=?
        AND x.kind IN ('connector','mcp') AND m.manifest_hash=? AND cr.deleted_ms IS NULL
        AND v.revision_no=m.revision_no AND m.reviewed_ms<=? AND v.recorded_ms<=? AND s.live=1 AND cs.conversation_id=?
        AND s.workspace_id=? AND s.project_id IS ?
        AND (x.scope_kind=0 OR (x.scope_kind=1 AND x.scope_id=s.workspace_id)
          OR (x.scope_kind=2 AND x.scope_id=s.project_id)))")
        .bind(session.as_str()).bind(&principal).bind(inst).bind(kind).bind(id)
        .bind(manifest.as_slice()).bind(at).bind(at).bind(chat.as_str())
        .bind(conversation.workspace.as_str()).bind(conversation.project.as_ref().map(|p|p.as_str()))
        .fetch_one(&mut **tx).await?;
    if live!=1{return Err(StoreError::AuthorityTransition);}
    Ok(principal)
}
#[cfg(feature="credential-mcp-oauth")]
async fn broker_login_on(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,
    session:&SessionId,conversation:&Scope,inst:&str,account:&str,epoch:u64,
    manifest:[u8;32],now:u64)->Result<String>{
    let principal=broker_context_on(tx,uid,scope,session,conversation,inst,account,epoch,manifest,now).await?;
    let (head,active):(i64,i64)=sqlx::query_as("SELECT coalesce(max(epoch),0),
        coalesce(sum(CASE WHEN revoked_ms IS NULL THEN 1 ELSE 0 END),0)
        FROM connector_account WHERE owner_id=? AND installation_id=? AND account_id=?")
        .bind(&principal).bind(inst).bind(account).fetch_one(&mut **tx).await?;
    if active!=0||head.checked_add(1)!=Some(int(epoch)?){return Err(StoreError::ExtensionTransition);}
    Ok(principal)
}
#[cfg(feature="credential-mcp-oauth")]
impl Instance {
    /// Check the exact next account epoch and current installed manifest.
    /// Must be rechecked after login; this is not an executable grant.
    pub async fn brokered_connector_login_ready(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,conversation:&Scope,inst:&str,account:&str,epoch:u64,
        manifest:[u8;32],now:u64)->Result<()> {
        let mut tx=self.pool.begin().await?;
        broker_login_on(&mut tx,uid,scope,session,conversation,inst,account,epoch,manifest,now).await?;
        tx.commit().await?;Ok(())
    }
    /// Publish only the already-created exact F18 locator. No fallback to
    /// a different account epoch, manifest, or scope after the OS write.
    #[cfg(feature="credential-mcp-oauth")]
    pub async fn record_brokered_connector_account(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,conversation:&Scope,inst:&str,account:&str,epoch:u64,
        manifest:[u8;32],environment:ConnectorEnvironment,vault_ref:&str,now:u64,
        record:&ai_tool_broker::connector_oauth::broker_record::Record,limits:crate::CasPhysicalLimits)->Result<ConnectorAccountKey>{
        use sha2::{Digest,Sha256};
        let b=record.binding();
        if b.scope!=*conversation||b.connector!=inst||b.account!=account||b.account_epoch!=epoch||b.manifest!=manifest
            ||vault_ref!=broker_locator(record.locator()){return Err(StoreError::ExtensionTransition);}
        let raw=record.metadata_bytes(now).map_err(|_|StoreError::AuthorityTransition)?;
        let blob=crate::VerifiedBlob{hash:Sha256::digest(&raw).into(),bytes:raw.len() as u64};
        let object=broker_object(vault_ref)?;
        let mut tx=self.pool.begin().await?;
        let principal=broker_login_on(&mut tx,uid,scope,session,conversation,inst,account,epoch,manifest,now).await?;
        let alias:i64=sqlx::query_scalar("SELECT count(*) FROM connector_account WHERE owner_id=? AND credential_ref=?")
            .bind(&principal).bind(vault_ref).fetch_one(&mut *tx).await?;
        if alias!=0{return Err(StoreError::AuthorityTransition);}
        // Metadata and account binding commit together. The CAS may retain
        // an orphan on failure, handled by the existing physical CAS audit.
        crate::physical_cas::put_physical_ref_on(&self.directory,&mut tx,&principal,scope,&object,blob,
            now,true,limits,raw.as_slice(),|_|true,|_|Ok(())).await?;
        sqlx::query("INSERT INTO connector_account(owner_id,installation_id,account_id,epoch,environment,credential_ref,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&principal).bind(inst).bind(account).bind(int(epoch)?)
            .bind(environment.as_str()).bind(vault_ref).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;Ok(ConnectorAccountKey{installation:inst.into(),account:account.into(),epoch})
    }
    /// Restore non-secret metadata only from the exact live account and
    /// verified CAS object. Caller still checks current F18 slot and
    /// independently reviewed OAuth Metadata; no grant is restored.
    #[cfg(feature="credential-mcp-oauth")]
    pub async fn restore_brokered_connector_record(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,binding:ai_tool_broker::connector_oauth::Binding,
        metadata:ai_tool_broker::connector_oauth::Metadata,environment:ConnectorEnvironment,
        vault_ref:&str,now:u64)->Result<ai_tool_broker::connector_oauth::broker_record::Record>{
        let (record,_)=self.restore_brokered_connector_snapshot(uid,scope,session,key,binding,metadata,environment,vault_ref,now).await?;
        Ok(record)
    }
    /// Restore the exact non-secret account record and its durable catalog
    /// head, including expired/missing catalog states. No exposure or token
    /// is recovered here; replacement must CAS against this head.
    pub async fn restore_brokered_connector_snapshot(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,binding:ai_tool_broker::connector_oauth::Binding,
        metadata:ai_tool_broker::connector_oauth::Metadata,environment:ConnectorEnvironment,
        vault_ref:&str,now:u64)->Result<(ai_tool_broker::connector_oauth::broker_record::Record,u64)>{
        use ai_tool_broker::connector_oauth::broker_record::Record;
        let (raw,head)=self.brokered_connector_record_snapshot(uid,scope,session,key,&binding,environment,vault_ref,now).await?;
        let record=Record::restore_metadata(&raw,binding,metadata,now).map_err(|_|StoreError::AuthorityTransition)?;
        if broker_locator(record.locator())!=vault_ref{return Err(StoreError::AuthorityTransition);}
        Ok((record,head))
    }
    /// Exact preflight for metadata re-discovery only. Verify the same
    /// active account and physical CAS record before any network review.
    /// Return a non-secret digest and catalog head, not record bytes.
    #[cfg(feature="credential-mcp-oauth")]
    pub async fn brokered_connector_recovery_head(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,binding:&ai_tool_broker::connector_oauth::Binding,
        environment:ConnectorEnvironment,vault_ref:&str,now:u64)->Result<(u64,[u8;32])>{
        use sha2::{Digest,Sha256};
        let (raw,head)=self.brokered_connector_record_snapshot(uid,scope,session,key,binding,environment,vault_ref,now).await?;
        Ok((head,Sha256::digest(&raw).into()))
    }
    /// Validate the same non-secret record at mount and before a new grant.
    /// No metadata supplied by the caller can replace the persisted bytes.
    #[cfg(feature="credential-mcp-oauth")]
    pub async fn verify_brokered_connector_record(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,
        record:&ai_tool_broker::connector_oauth::broker_record::Record,
        environment:ConnectorEnvironment,vault_ref:&str,now:u64)->Result<()> {
        if broker_locator(record.locator())!=vault_ref{return Err(StoreError::AuthorityTransition);}
        let (raw,_)=self.brokered_connector_record_snapshot(uid,scope,session,key,record.binding(),environment,vault_ref,now).await?;
        if raw!=record.metadata_bytes(now).map_err(|_|StoreError::AuthorityTransition)?{
            return Err(StoreError::AuthorityTransition);
        }
        Ok(())
    }
    #[cfg(feature="credential-mcp-oauth")]
    async fn brokered_connector_record_snapshot(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,binding:&ai_tool_broker::connector_oauth::Binding,
        environment:ConnectorEnvironment,vault_ref:&str,now:u64)->Result<(Vec<u8>,u64)>{
        use ai_tool_broker::connector_oauth::broker_record::MAX_METADATA_BYTES;
        if binding.connector!=key.installation||binding.account!=key.account||binding.account_epoch!=key.epoch{return Err(StoreError::AuthorityTransition);}
        let object=broker_object(vault_ref)?;
        let mut tx=self.pool.begin().await?;
        let principal=broker_context_on(&mut tx,uid,scope,session,&binding.scope,&key.installation,
            &key.account,key.epoch,binding.manifest,now).await?;
        let (kind,id)=scope.parts();
        let hash:Option<Vec<u8>>=sqlx::query_scalar("SELECT r.blob_hash FROM connector_account a
            JOIN cas_ref r ON r.owner_id=a.owner_id AND r.scope_kind=? AND r.scope_id=?
            AND r.namespace='artifact' AND r.object_id=? AND r.deleted_ms IS NULL AND r.pinned=1
            WHERE a.owner_id=? AND a.installation_id=? AND a.account_id=? AND a.epoch=?
            AND a.environment=? AND a.credential_ref=? AND a.revoked_ms IS NULL AND a.bound_ms<=?
            AND r.created_ms=a.bound_ms
            AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id
              AND q.installation_id=a.installation_id AND q.account_id=a.account_id)")
            .bind(kind).bind(id).bind(&object.id).bind(&principal).bind(&key.installation)
            .bind(&key.account).bind(int(key.epoch)?).bind(environment.as_str()).bind(vault_ref).bind(int(now)?)
            .fetch_optional(&mut *tx).await?;
        let hash=decode_hash(hash.ok_or(StoreError::AuthorityTransition)?)?;
        tx.commit().await?;
        let raw=self.read_cas_bytes(uid,scope,&object,hash,MAX_METADATA_BYTES as u64).await?;
        let mut tx=self.pool.begin().await?;
        let current=broker_context_on(&mut tx,uid,scope,session,&binding.scope,&key.installation,
            &key.account,key.epoch,binding.manifest,now).await?;
        let exact:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_account a JOIN cas_ref r ON r.owner_id=a.owner_id AND r.scope_kind=? AND r.scope_id=? AND r.namespace='artifact' AND r.object_id=? AND r.deleted_ms IS NULL AND r.pinned=1 AND r.created_ms=a.bound_ms WHERE a.owner_id=? AND a.installation_id=? AND a.account_id=? AND a.epoch=? AND a.environment=? AND a.credential_ref=? AND a.revoked_ms IS NULL AND a.bound_ms<=? AND r.blob_hash=? AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id AND q.account_id=a.account_id))")
            .bind(kind).bind(id).bind(&object.id).bind(&current).bind(&key.installation).bind(&key.account)
            .bind(int(key.epoch)?).bind(environment.as_str()).bind(vault_ref).bind(int(now)?).bind(hash.as_slice()).fetch_one(&mut *tx).await?;
        if current!=principal||exact!=1{return Err(StoreError::AuthorityTransition);}
        let head:i64=sqlx::query_scalar("SELECT coalesce(max(catalog_no),0) FROM connector_catalog_revision
            WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=?")
            .bind(&principal).bind(&key.installation).bind(&key.account).bind(int(key.epoch)?)
            .fetch_one(&mut *tx).await?;
        // Never skip an incomplete historical publication. The existing
        // recovery/retirement path must resolve it before a replacement.
        if head>0{
            let sealed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_catalog_revision c
                JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
                WHERE c.owner_id=? AND c.installation_id=? AND c.account_id=? AND c.epoch=? AND c.catalog_no=?
                AND c.observed_ms<=? AND z.sealed_ms<=?)")
                .bind(&principal).bind(&key.installation).bind(&key.account).bind(int(key.epoch)?)
                .bind(head).bind(int(now)?).bind(int(now)?).fetch_one(&mut *tx).await?;
            if sealed!=1{return Err(StoreError::AuthorityTransition);}
        }
        tx.commit().await?;Ok((raw,uint(head)?))
    }
}

#[cfg(feature="credential-mcp-oauth")]
fn broker_locator(locator:[u8;32])->String{
    use std::fmt::Write;let mut s=String::from("cred_");
    for b in locator{let _=write!(s,"{b:02x}");}s
}
#[cfg(feature="credential-mcp-oauth")]
fn broker_object(reference:&str)->Result<crate::CasObject>{
    let hex=reference.strip_prefix("cred_").ok_or(StoreError::AuthorityTransition)?;
    if hex.len()!=64||!hex.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){
        return Err(StoreError::AuthorityTransition);
    }
    Ok(crate::CasObject{namespace:crate::CasNamespace::Artifact,id:format!("oauth_meta_{hex}")})
}

#[cfg(feature="credential-mcp-oauth")]
impl Instance {
    /// Seal a reviewed remote catalog with the *physical* input schemas
    /// required by F01's dispatcher. All rows (including initial Off
    /// selections) commit together; no separate catalog/schema write gap.
    /// Only the canonical host invokes this after explicit discovery review.
    #[allow(clippy::too_many_arguments)]
    pub async fn seal_brokered_mcp_catalog(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&ConnectorAccountKey,
        record:&ai_tool_broker::connector_oauth::broker_record::Record,
        environment:ConnectorEnvironment,expected:u64,
        target:&ai_tool_broker::mcp_discovery::Target,
        discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::discovery::Discovery,
        catalog:&ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,
        now:u64,limits:crate::CasPhysicalLimits)->Result<CatalogKey>{
        use sha2::{Digest,Sha256};
        use ai_tool_broker::{Action,connectors::Transport};
        let b=record.binding();let s=catalog.session();
        let expected_environment=match s.binding.environment{
            ai_tool_broker::connectors::Environment::Development=>ConnectorEnvironment::Development,
            ai_tool_broker::connectors::Environment::Test=>ConnectorEnvironment::Test,
            ai_tool_broker::connectors::Environment::Production=>ConnectorEnvironment::Production,
        };
        let expiry=record.expires_ms().min(discovery.snapshot().expires_ms());
        if expiry<=now||environment!=expected_environment||b.account!=key.account||b.account_epoch!=key.epoch
            ||target.scope!=b.scope||target.account_epoch!=b.account_epoch
            ||target.binding!=s.binding||s.protocol_revision!=discovery.version()
            ||matches!(discovery,ai_tool_broker::connectors::invocation::dispatcher::mcp::discovery::Discovery::Stateless(s) if !s.is_stateless())
            ||b.connector!=key.installation||b.connector!=s.binding.key.connector||b.account!=s.binding.key.account
            ||b.manifest!=s.binding.manifest_sha256||b.policy_revision!=s.binding.policy_revision
            ||target.endpoint!=record.resource()||target.authorization!=record.authorization()
            ||catalog.transport_kind()!=Transport::RemoteHttp
            ||catalog.descriptors().is_empty()||catalog.descriptors().len()>256{
            return Err(StoreError::AuthorityTransition);
        }
        let vault_ref=broker_locator(record.locator());
        self.verify_brokered_connector_record(uid,scope,session,key,record,environment,&vault_ref,now).await?;
        let candidates=discovery.snapshot().candidates(target,now).map_err(|_|StoreError::AuthorityTransition)?;
        let mut tx=self.pool.begin().await?;
        let principal=broker_context_on(&mut tx,uid,scope,session,&b.scope,&key.installation,
            &key.account,key.epoch,b.manifest,now).await?;
        let (kind,id)=scope.parts();let at=int(now)?;let epoch=int(key.epoch)?;
        let object=broker_object(&vault_ref)?;
        let metadata_hash:[u8;32]=Sha256::digest(record.metadata_bytes(now).map_err(|_|StoreError::AuthorityTransition)?).into();
        let live:Option<i64>=sqlx::query_scalar("SELECT x.revision_no FROM connector_account a
            JOIN extension_current_revision x USING(owner_id,installation_id)
            JOIN cas_ref r ON r.owner_id=a.owner_id AND r.scope_kind=? AND r.scope_id=?
            AND r.namespace='artifact' AND r.object_id=? AND r.blob_hash=? AND r.deleted_ms IS NULL AND r.pinned=1
            WHERE a.owner_id=? AND a.installation_id=? AND a.account_id=? AND a.epoch=?
            AND a.credential_ref=? AND a.environment=? AND a.revoked_ms IS NULL
            AND a.bound_ms<=? AND r.created_ms=a.bound_ms
            AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id
                AND q.installation_id=a.installation_id AND q.account_id=a.account_id)")
            .bind(kind).bind(id).bind(&object.id).bind(metadata_hash.as_slice())
            .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch)
            .bind(&vault_ref).bind(environment.as_str()).bind(at).fetch_optional(&mut *tx).await?;
        let revision=live.ok_or(StoreError::AuthorityTransition)?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(catalog_no),0) FROM connector_catalog_revision
            WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=?")
            .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch).fetch_one(&mut *tx).await?;
        let next=version_after(current,expected)?;
        let digest=discovery.reviewed_digest(catalog);
        sqlx::query("INSERT INTO connector_catalog_revision VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch).bind(next)
            .bind(revision).bind(digest.as_slice()).bind(at).bind(int(expiry)?).execute(&mut *tx).await?;
        let mut schemas=Vec::new();
        for d in catalog.descriptors(){
            let name=&d.key.name;
            if !valid_id(name)||d.action!=Action::Read||d.key.connector!=b.connector
                ||d.key.account!=b.account||d.key.version!=target.manifest.version{
                return Err(StoreError::AuthorityTransition);
            }
            let candidate=candidates.iter().find(|c|c.name==name&&c.schema_hash==d.schema_sha256)
                .ok_or(StoreError::AuthorityTransition)?;
            if candidate.description.filter(|v|!v.trim().is_empty()).unwrap_or(candidate.name)!=d.description{
                return Err(StoreError::AuthorityTransition);
            }
            let raw=catalog.input_schema(&d.key).ok_or(StoreError::AuthorityTransition)?;
            if raw.is_empty()||raw.len()>65536||discovery.snapshot().schema(target,name,d.schema_sha256,now,true)
                .map_err(|_|StoreError::AuthorityTransition)?!=raw.as_bytes(){
                return Err(StoreError::AuthorityTransition);
            }
            crate::validate_schema_document(raw)?;
            let hash:[u8;32]=Sha256::digest(raw.as_bytes()).into();
            if hash!=d.schema_sha256{return Err(StoreError::AuthorityTransition);}
            // Domain separation and length prefixes avoid ID aliases.
            let mut h=Sha256::new();h.update(b"f01-mcp-schema-ref-v1");
            for v in [&principal,&key.installation,&key.account,name]{
                h.update((v.len() as u64).to_be_bytes());h.update(v.as_bytes());
            }
            h.update(epoch.to_be_bytes());h.update(next.to_be_bytes());
            let mut reference=String::from("mcp_schema_");
            use std::fmt::Write;for byte in h.finalize(){let _=write!(reference,"{byte:02x}");}
            let object=crate::CasObject{namespace:crate::CasNamespace::Artifact,id:reference};
            let blob=crate::VerifiedBlob{hash,bytes:raw.len() as u64};
            crate::physical_cas::put_physical_ref_on(&self.directory,&mut tx,&principal,scope,&object,blob,
                now,true,limits,raw.as_bytes(),|_|true,|_|Ok(())).await?;
            sqlx::query("INSERT INTO connector_tool VALUES(?,?,?,?,?,?,?,?)")
                .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch).bind(next)
                .bind(name).bind(hash.as_slice()).bind(ToolAction::Read.as_str()).execute(&mut *tx).await?;
            schemas.push((name.clone(),object,blob));
        }
        sqlx::query("INSERT INTO connector_catalog_seal VALUES(?,?,?,?,?,?)")
            .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch).bind(next).bind(at)
            .execute(&mut *tx).await?;
        for (name,object,blob) in schemas{
            sqlx::query("INSERT INTO connector_schema_binding(owner_id,installation_id,account_id,epoch,catalog_no,tool_id,
                scope_kind,scope_id,namespace,object_ref,schema_hash,bytes,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")
                .bind(&principal).bind(&key.installation).bind(&key.account).bind(epoch).bind(next).bind(&name)
                .bind(kind).bind(id).bind("artifact").bind(&object.id).bind(blob.hash.as_slice())
                .bind(int(blob.bytes)?).bind(at).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO tool_exposure_revision VALUES(?,?,?,?,?,?,?,?,?,?,?)")
                .bind(&principal).bind(3_i64).bind(session.as_str()).bind(&key.installation).bind(&key.account)
                .bind(epoch).bind(next).bind(&name).bind(1_i64).bind("off").bind(at).execute(&mut *tx).await?;
        }
        tx.commit().await?;Ok(CatalogKey{account:key.clone(),revision:uint(next)?})
    }
}

#[cfg(feature="credential-mcp-oauth")]
impl Instance {
    /// Product selection uses the same exposure journal as the metadata API.
    /// The exact reviewed account record, sealed catalog, schema bytes, policy
    /// and existing selection must still be current in the publication CAS.
    pub async fn select_brokered_mcp_tool(&self,uid:u32,scope:&PreferenceScope,session:&SessionId,
        k:&CatalogKey,record:&ai_tool_broker::connector_oauth::broker_record::Record,
        environment:ConnectorEnvironment,catalog_hash:[u8;32],target_hash:[u8;32],tool:&str,schema_hash:[u8;32],
        expected:&ExposureSelection,mode:ExposureMode,now:u64)->Result<u64>{
        use sha2::{Digest,Sha256};
        let b=record.binding();
        if !key_ok(&k.account)||k.revision==0||!valid_id(tool)||b.connector!=k.account.installation
            ||b.account!=k.account.account||b.account_epoch!=k.account.epoch||expected.version==0
            ||!valid_hash(&catalog_hash)||!valid_hash(&target_hash)||!valid_hash(&schema_hash){
            return Err(StoreError::AuthorityTransition);
        }
        let reference=broker_locator(record.locator());
        self.verify_brokered_connector_record(uid,scope,session,&k.account,record,environment,&reference,now).await?;
        let metadata_hash:[u8;32]=Sha256::digest(record.metadata_bytes(now).map_err(|_|StoreError::AuthorityTransition)?).into();
        let object=broker_object(&reference)?;
        let (kind,id)=scope.parts();let at=int(now)?;
        let mut tx=self.pool.begin().await?;
        let principal=broker_context_on(&mut tx,uid,scope,session,&b.scope,&k.account.installation,&k.account.account,k.account.epoch,b.manifest,now).await?;
        let row:Option<(String,i64,String,i64)>=sqlx::query_as("SELECT p.object_ref,p.bytes,e.mode,e.version_no
            FROM connector_schema_binding p JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
            JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
            JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
            JOIN connector_account a USING(owner_id,installation_id,account_id,epoch)
            JOIN extension_current_revision x USING(owner_id,installation_id)
            JOIN extension_activation v ON v.owner_id=x.owner_id AND v.installation_id=x.installation_id AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q WHERE q.owner_id=x.owner_id AND q.installation_id=x.installation_id)
            JOIN cas_ref r ON r.owner_id=p.owner_id AND r.scope_kind=p.scope_kind AND r.scope_id=p.scope_id AND r.namespace=p.namespace AND r.object_id=p.object_ref AND r.blob_hash=p.schema_hash
            JOIN cas_blob cb ON cb.hash=r.blob_hash AND cb.bytes=p.bytes
            JOIN cas_ref m ON m.owner_id=p.owner_id AND m.scope_kind=p.scope_kind AND m.scope_id=p.scope_id AND m.namespace='artifact' AND m.object_id=?1 AND m.blob_hash=?2
            JOIN tool_exposure_revision e USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
            WHERE p.owner_id=?3 AND p.installation_id=?4 AND p.account_id=?5 AND p.epoch=?6 AND p.catalog_no=?7 AND p.tool_id=?8
            AND p.scope_kind=?9 AND p.scope_id=?10 AND p.schema_hash=?11 AND t.schema_hash=p.schema_hash AND t.action='read'
            AND a.credential_ref=?12 AND a.environment=?13 AND a.revoked_ms IS NULL AND a.bound_ms<=?14
            AND a.epoch=(SELECT max(q.epoch) FROM connector_account q WHERE q.owner_id=a.owner_id AND q.installation_id=a.installation_id AND q.account_id=a.account_id)
            AND c.catalog_hash=?15 AND c.catalog_no=(SELECT max(q.catalog_no) FROM connector_catalog_revision q WHERE q.owner_id=c.owner_id AND q.installation_id=c.installation_id AND q.account_id=c.account_id AND q.epoch=c.epoch)
            AND c.installation_revision=x.revision_no AND v.revision_no=c.installation_revision AND v.recorded_ms<=?14
            AND c.observed_ms>=v.recorded_ms AND c.observed_ms<=?14 AND c.expires_ms>?14 AND z.sealed_ms<=?14
            AND r.deleted_ms IS NULL AND r.pinned=1 AND p.created_ms<=?14 AND m.deleted_ms IS NULL AND m.pinned=1 AND m.created_ms=a.bound_ms
            AND e.scope_kind=3 AND e.scope_id=?16 AND e.recorded_ms<=?14
            AND e.version_no=(SELECT max(q.version_no) FROM tool_exposure_revision q WHERE q.owner_id=e.owner_id AND q.scope_kind=e.scope_kind AND q.scope_id=e.scope_id AND q.installation_id=e.installation_id AND q.account_id=e.account_id AND q.epoch=e.epoch AND q.catalog_no=e.catalog_no AND q.tool_id=e.tool_id)")
            .bind(&object.id).bind(metadata_hash.as_slice()).bind(&principal).bind(&k.account.installation)
            .bind(&k.account.account).bind(int(k.account.epoch)?).bind(int(k.revision)?).bind(tool)
            .bind(kind).bind(id).bind(schema_hash.as_slice()).bind(&reference).bind(environment.as_str()).bind(at)
            .bind(catalog_hash.as_slice()).bind(session.as_str()).fetch_optional(&mut *tx).await?;
        let (schema,bytes,current,version)=row.ok_or(StoreError::AuthorityTransition)?;
        if uint(version)?!=expected.version||ExposureMode::parse(&current)?!=expected.mode||!valid_id(&schema)||bytes<=0||bytes>65536{
            return Err(StoreError::AuthorityTransition);
        }
        let policy=crate::effective_tool_policy::evaluate_on(&mut tx,uid,session,ToolAction::Read,target_hash,now).await?;
        if mode!=ExposureMode::Off&&(policy.decision==crate::PolicyDecision::Deny||policy.workspace_revision.is_none()){
            return Err(StoreError::AuthorityTransition);
        }
        // F01 has a single connection: do NOT start a nested pool transaction.
        // The exact scoped row and byte count above authorize this private
        // physical read, which still checks the entire digest and file stamp.
        let raw=crate::physical_cas::read_verified_blob(&self.directory,
            crate::VerifiedBlob{hash:schema_hash,bytes:uint(bytes)?},65536)?;
        if raw.len() as i64!=bytes{return Err(StoreError::AuthorityTransition);}
        crate::validate_schema_document(std::str::from_utf8(&raw).map_err(|_|StoreError::AuthorityTransition)?)?;
        let next=set_exposure_on(&mut tx,&principal,&PreferenceScope::Session(session.clone()),k,tool,expected.version,mode,now).await?;
        tx.commit().await?;Ok(next)
    }
}

#[cfg(feature="credential-mcp-oauth")]
impl Instance {
    /// Principal-wide orphan check imported from #13: any historical
    /// publication or CAS reference (even a tombstone) owns its cleanup.
    /// Any unresolved connector effect blocks removal of an unknown slot.
    pub async fn brokered_connector_orphan_ready(&self,uid:u32,expected_owner:&ai_domain::OwnerId,
        vault_ref:&str)->Result<()> {
        let object=broker_object(vault_ref)?;
        let mut tx=self.pool.begin().await?;
        let principal=owner(&mut tx,uid,&PreferenceScope::Global).await?;
        if principal!=expected_owner.as_str(){return Err(StoreError::OwnerBinding);}
        let refs:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_account
            WHERE owner_id=? AND credential_ref=?) OR EXISTS(SELECT 1 FROM cas_ref
            WHERE owner_id=? AND namespace='artifact' AND object_id=?)")
            .bind(&principal).bind(vault_ref).bind(&principal).bind(&object.id)
            .fetch_one(&mut *tx).await?;
        let unresolved:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_call_intent i
            JOIN tool_call_status s USING(owner_id,call_id)
            WHERE i.owner_id=? AND i.account_epoch IS NOT NULL
            AND s.state IN ('pending','dispatch_intent','unknown'))")
            .bind(&principal).fetch_one(&mut *tx).await?;
        if refs!=0||unresolved!=0{return Err(StoreError::AuthorityTransition);}
        tx.commit().await?;Ok(())
    }
}

#[cfg(feature="credential-mcp-oauth")]
impl Instance{
    /// Physical readback for the exact newly sealed discovery. Must run
    /// before F18 releases the original credential-use hold. The raw
    /// response is not persisted; each reviewed schema is checked against
    /// its own scoped pinned CAS bytes, and all exposures remain Off.
    pub async fn verify_brokered_mcp_publication(&self,uid:u32,scope:&PreferenceScope,
        session:&SessionId,key:&CatalogKey,record:&ai_tool_broker::connector_oauth::broker_record::Record,
        environment:ConnectorEnvironment,target:&ai_tool_broker::mcp_discovery::Target,
        discovery:&ai_tool_broker::connectors::invocation::dispatcher::mcp::discovery::Discovery,
        catalog:&ai_tool_broker::connectors::invocation::dispatcher::mcp::ReviewedCatalog,now:u64)->Result<()>{
        use sha2::{Digest,Sha256};
        let b=record.binding();let reference=broker_locator(record.locator());
        let expiry=record.expires_ms().min(discovery.snapshot().expires_ms());
        let digest=discovery.reviewed_digest(catalog);
        if key.revision==0||now>=expiry||target.scope!=b.scope
            ||target.binding!=catalog.session().binding||target.account_epoch!=b.account_epoch
            ||target.authorization!=record.authorization()||target.endpoint!=record.resource()
            ||catalog.descriptors().is_empty(){return Err(StoreError::AuthorityTransition);}
        self.verify_brokered_connector_record(uid,scope,session,&key.account,record,environment,&reference,now).await?;
        let saved=self.read_connector_catalog(uid,scope,&key.account,now).await?.ok_or(StoreError::AuthorityTransition)?;
        if saved.key!=*key||saved.hash!=digest||saved.expires_ms!=expiry||saved.tools.len()!=catalog.descriptors().len(){
            return Err(StoreError::AuthorityTransition);
        }
        let (kind,id)=scope.parts();let at=int(now)?;let mut tx=self.pool.begin().await?;
        let principal=broker_context_on(&mut tx,uid,scope,session,&b.scope,&key.account.installation,
            &key.account.account,key.account.epoch,b.manifest,now).await?;
        let sealed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_catalog_revision c
            JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no)
            JOIN extension_current_revision x USING(owner_id,installation_id)
            WHERE c.owner_id=?1 AND c.installation_id=?2 AND c.account_id=?3 AND c.epoch=?4 AND c.catalog_no=?5
            AND c.catalog_hash=?6 AND c.expires_ms=?7 AND c.observed_ms<=?8 AND z.sealed_ms<=?8
            AND c.installation_revision=x.revision_no AND c.catalog_no=(SELECT max(p.catalog_no)
            FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id
            AND p.account_id=c.account_id AND p.epoch=c.epoch))")
            .bind(&principal).bind(&key.account.installation).bind(&key.account.account).bind(int(key.account.epoch)?)
            .bind(int(key.revision)?).bind(digest.as_slice()).bind(int(expiry)?).bind(at).fetch_one(&mut *tx).await?;
        if sealed!=1{return Err(StoreError::AuthorityTransition);}
        for descriptor in catalog.descriptors(){
            let name=&descriptor.key.name;
            if descriptor.action!=ai_tool_broker::Action::Read||!saved.tools.iter().any(|t|
                t.id==*name&&t.schema_hash==descriptor.schema_sha256&&t.action==ToolAction::Read){
                return Err(StoreError::AuthorityTransition);
            }
            let raw=catalog.input_schema(&descriptor.key).ok_or(StoreError::AuthorityTransition)?;
            if raw.is_empty()||raw.len()>65536
                ||discovery.snapshot().schema(target,name,descriptor.schema_sha256,now,true)
                    .map_err(|_|StoreError::AuthorityTransition)?!=raw.as_bytes()
                ||<[u8;32]>::from(Sha256::digest(raw.as_bytes()))!=descriptor.schema_sha256{
                return Err(StoreError::AuthorityTransition);
            }
            let row:Option<i64>=sqlx::query_scalar("SELECT p.bytes FROM connector_schema_binding p
                JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
                JOIN cas_ref r ON r.owner_id=p.owner_id AND r.scope_kind=p.scope_kind AND r.scope_id=p.scope_id
                  AND r.namespace=p.namespace AND r.object_id=p.object_ref AND r.blob_hash=p.schema_hash
                JOIN cas_blob cb ON cb.hash=r.blob_hash AND cb.bytes=p.bytes
                JOIN tool_exposure_revision e USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id)
                WHERE p.owner_id=?1 AND p.installation_id=?2 AND p.account_id=?3 AND p.epoch=?4 AND p.catalog_no=?5
                AND p.tool_id=?6 AND p.scope_kind=?7 AND p.scope_id=?8 AND p.namespace='artifact'
                AND p.schema_hash=?9 AND t.schema_hash=p.schema_hash AND t.action='read'
                AND r.deleted_ms IS NULL AND r.pinned=1 AND p.created_ms<=?10
                AND e.scope_kind=3 AND e.scope_id=?11 AND e.version_no=1 AND e.mode='off' AND e.recorded_ms<=?10
                AND NOT EXISTS(SELECT 1 FROM tool_exposure_revision q WHERE q.owner_id=e.owner_id
                  AND q.scope_kind=e.scope_kind AND q.scope_id=e.scope_id AND q.installation_id=e.installation_id
                  AND q.account_id=e.account_id AND q.epoch=e.epoch AND q.catalog_no=e.catalog_no
                  AND q.tool_id=e.tool_id AND q.version_no>1)")
                .bind(&principal).bind(&key.account.installation).bind(&key.account.account)
                .bind(int(key.account.epoch)?).bind(int(key.revision)?).bind(name).bind(kind).bind(id)
                .bind(descriptor.schema_sha256.as_slice()).bind(at).bind(session.as_str())
                .fetch_optional(&mut *tx).await?;
            let bytes=uint(row.ok_or(StoreError::AuthorityTransition)?)?;
            if bytes!=raw.len() as u64{return Err(StoreError::AuthorityTransition);}
            let physical=crate::physical_cas::read_verified_blob(&self.directory,
                crate::VerifiedBlob{hash:descriptor.schema_sha256,bytes},65536)?;
            if physical.as_slice()!=raw.as_bytes(){return Err(StoreError::AuthorityTransition);}
        }
        tx.commit().await?;
        self.verify_brokered_connector_record(uid,scope,session,&key.account,record,environment,&reference,now).await?;
        Ok(())
    }
}
