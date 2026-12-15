//! Offline connector account/catalog declarations. No OAuth, credentials,
//! network, MCP processes, schema execution or effective tool exposure.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::extension_metadata::{installation, version_after};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError, ToolAction};
use std::collections::BTreeSet;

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
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        k: &CatalogKey,
        tool: &str,
        expected: u64,
        mode: ExposureMode,
        now: u64,
    ) -> Result<u64> {
        if !key_ok(&k.account) || k.revision == 0 || !valid_id(tool) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let a = &k.account;
        let epoch = int(a.epoch)?;
        let rev = int(k.revision)?;
        let at = int(now)?;
        let row:Option<(i64,i64)>=sqlx::query_as("SELECT version_no,recorded_ms FROM tool_exposure_revision WHERE owner_id=? AND scope_kind=? AND scope_id=? AND installation_id=? AND account_id=? AND epoch=? AND catalog_no=? AND tool_id=? ORDER BY version_no DESC LIMIT 1")
            .bind(&owner).bind(kind).bind(id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(tool).fetch_optional(&mut *tx).await?;
        let next = version_after(row.map_or(0, |r| r.0), expected)?;
        if row.is_some_and(|r| r.1 > at) {
            return Err(StoreError::ExtensionTransition);
        }
        // Ensure installation scope is still live; v21 ancestry alone is not enough.
        let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM extension_installation i JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id WHERE i.owner_id=? AND i.installation_id=? AND s.live=1)")
            .bind(&owner).bind(&a.installation).fetch_one(&mut *tx).await?;
        if live != 1 {
            return Err(StoreError::ExtensionTransition);
        }
        sqlx::query("INSERT INTO tool_exposure_revision VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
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
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(next)
    }
    /// Exact scope and exact catalog/tool; stale/expired/revoked returns None.
    /// No selection is interpreted as a permission or inherited automatically.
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
        let row:Option<(i64,String)>=sqlx::query_as("SELECT e.version_no,e.mode FROM tool_exposure_revision e JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id JOIN owner_preference_scope target ON target.owner_id=e.owner_id AND target.kind=e.scope_kind AND target.id=e.scope_id WHERE e.owner_id=?1 AND e.scope_kind=?2 AND e.scope_id=?3 AND e.installation_id=?4 AND e.account_id=?5 AND e.epoch=?6 AND e.catalog_no=?7 AND e.tool_id=?8 AND e.recorded_ms<=?9 AND source.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND a.revoked_ms IS NULL AND a.bound_ms<=?9 AND z.sealed_ms<=?9 AND c.expires_ms>?9 AND c.installation_revision=x.revision_no AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch) AND e.version_no=(SELECT max(p.version_no) FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id)")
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
