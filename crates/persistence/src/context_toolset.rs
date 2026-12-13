//! Exact session exposure selection over explicitly supplied catalogs.
//! Metadata and schema verification only; not a tool grant or adapter.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::extension_metadata::installation;
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::schema_document::{MAX_SCHEMA_BYTES, validate_schema_document};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, CatalogKey, CatalogTool, ExposureMode, Instance,
    PreferenceScope, Result, StoreError, ToolAction, VerifiedBlob,
};
use ai_domain::{ProjectId, SessionId, WorkspaceId};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

const MAX_CATALOGS: usize = 16;
const MAX_TOOLS: usize = 256;
const MAX_TOTAL_SCHEMA_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextTool {
    pub catalog: CatalogKey,
    pub tool: CatalogTool,
    pub exposure_version: u64,
    pub mode: ExposureMode,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct CatalogIdentity {
    key: CatalogKey,
    activation: u64,
    installation_revision: u64,
    hash: [u8; 32],
    expires_ms: u64,
}
/// Query and identity are retained in memory only, no Debug or serialization.
pub struct ContextToolset {
    uid: u32,
    owner_id: String,
    session: SessionId,
    catalogs: Vec<CatalogKey>,
    identities: Vec<CatalogIdentity>,
    query: Option<String>,
    max_tools: usize,
    observed_ms: u64,
    tools: Vec<ContextTool>,
    omitted: usize,
    fingerprint: [u8; 32],
}
impl ContextToolset {
    pub fn tools(&self) -> &[ContextTool] {
        &self.tools
    }
    pub fn omitted_on_demand(&self) -> usize {
        self.omitted
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
}
/// Verified JSON object bytes only. No tool definition execution, remote
/// reference resolution, arguments validation or permission inference.
pub struct ContextToolSchema<'a> {
    pub tool: &'a ContextTool,
    pub schema: &'a str,
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn key_order(k: &CatalogKey) -> (&str, &str, u64, u64) {
    (
        &k.account.installation,
        &k.account.account,
        k.account.epoch,
        k.revision,
    )
}
fn hash_key(h: &mut Sha256, k: &CatalogKey) {
    field(h, k.account.installation.as_bytes());
    field(h, k.account.account.as_bytes());
    h.update(k.account.epoch.to_le_bytes());
    h.update(k.revision.to_le_bytes());
}
fn fingerprint(
    owner: &str,
    session: &SessionId,
    catalogs: &[CatalogIdentity],
    tools: &[ContextTool],
) -> [u8; 32] {
    let mut h = Sha256::new();
    field(&mut h, b"ai-context-toolset-v1");
    field(&mut h, owner.as_bytes());
    field(&mut h, session.as_str().as_bytes());
    h.update((catalogs.len() as u64).to_le_bytes());
    for c in catalogs {
        hash_key(&mut h, &c.key);
        h.update(c.activation.to_le_bytes());
        h.update(c.installation_revision.to_le_bytes());
        h.update(c.hash);
        h.update(c.expires_ms.to_le_bytes());
    }
    h.update((tools.len() as u64).to_le_bytes());
    for t in tools {
        hash_key(&mut h, &t.catalog);
        field(&mut h, t.tool.id.as_bytes());
        h.update(t.tool.schema_hash);
        field(&mut h, t.tool.action.as_str().as_bytes());
        h.update(t.exposure_version.to_le_bytes());
        h.update([if t.mode == ExposureMode::AlwaysExposed {
            1
        } else {
            2
        }]);
    }
    h.finalize().into()
}
impl Instance {
    /// Explicit catalogs only, exact session exposure (no implicit enablement
    /// from ancestor scopes). Always-exposed tools are mandatory; on-demand
    /// tools match literal case-insensitive ID substrings. Off/absent tools are
    /// never surfaced. No descriptions available in v21. No authority claim.
    pub async fn select_context_toolset(
        &self,
        uid: u32,
        session: &SessionId,
        catalogs: &[CatalogKey],
        query: Option<&str>,
        max_tools: usize,
        now: u64,
    ) -> Result<ContextToolset> {
        if catalogs.len() > MAX_CATALOGS
            || !(1..=MAX_TOOLS).contains(&max_tools)
            || query.is_some_and(|q| {
                q.trim().is_empty() || q.len() > 128 || q.chars().any(char::is_control)
            })
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut keys = catalogs.to_vec();
        keys.sort_by(|a, b| key_order(a).cmp(&key_order(b)));
        let mut unique = BTreeSet::new();
        for k in &keys {
            if !valid_id(&k.account.installation)
                || !valid_id(&k.account.account)
                || k.account.epoch == 0
                || k.revision == 0
                || !unique.insert((&k.account.installation, &k.account.account))
            {
                return Err(StoreError::ExtensionTransition);
            }
        }
        drop(unique);
        let query = query.map(str::to_lowercase);
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &scope).await?;
        let at = int(now)?;
        let mut identities = Vec::new();
        let mut always = Vec::new();
        let mut demand = Vec::new();
        for k in &keys {
            let a = &k.account;
            let epoch = int(a.epoch)?;
            let rev = int(k.revision)?;
            let row:Option<(i64,i64,Vec<u8>,i64)>=sqlx::query_as(
                "SELECT c.installation_revision,v.version_no,c.catalog_hash,c.expires_ms FROM connector_catalog_revision c JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_activation v ON v.owner_id=i.owner_id AND v.installation_id=i.installation_id AND v.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=i.owner_id AND p.installation_id=i.installation_id) JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id JOIN owner_preference_scope target ON target.owner_id=i.owner_id AND target.kind=3 AND target.id=?1 WHERE c.owner_id=?2 AND c.installation_id=?3 AND c.account_id=?4 AND c.epoch=?5 AND c.catalog_no=?6 AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch) AND source.live=1 AND target.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND a.revoked_ms IS NULL AND a.bound_ms<=?7 AND z.sealed_ms<=?7 AND c.expires_ms>?7 AND v.recorded_ms<=?7 AND c.installation_revision=x.revision_no")
                .bind(session.as_str()).bind(&owner_id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(at).fetch_optional(&mut *tx).await?;
            let (inst, activation, hash, expires) = row.ok_or(StoreError::ExtensionTransition)?;
            let hash = decode_hash(hash)?;
            if !valid_hash(&hash) || inst <= 0 || activation <= 0 {
                return Err(StoreError::Integrity);
            }
            identities.push(CatalogIdentity {
                key: k.clone(),
                activation: uint(activation)?,
                installation_revision: uint(inst)?,
                hash,
                expires_ms: uint(expires)?,
            });
            let rows:Vec<(String,Vec<u8>,String,i64,String,i64)>=sqlx::query_as(
                "SELECT t.tool_id,t.schema_hash,t.action,e.version_no,e.mode,e.recorded_ms FROM connector_tool t JOIN tool_exposure_revision e USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id) WHERE t.owner_id=?1 AND t.installation_id=?2 AND t.account_id=?3 AND t.epoch=?4 AND t.catalog_no=?5 AND e.scope_kind=3 AND e.scope_id=?6 AND e.version_no=(SELECT max(p.version_no) FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id) ORDER BY t.tool_id LIMIT 257")
                .bind(&owner_id).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(session.as_str()).fetch_all(&mut *tx).await?;
            if rows.len() > 256 {
                return Err(StoreError::Integrity);
            }
            for (id, hash, action, version, mode, recorded) in rows {
                if recorded > at {
                    return Err(StoreError::ExtensionTransition);
                }
                if !valid_id(&id) || version <= 0 {
                    return Err(StoreError::Integrity);
                }
                let mode = match mode.as_str() {
                    "off" => continue,
                    "on_demand" => ExposureMode::OnDemand,
                    "always_exposed" => ExposureMode::AlwaysExposed,
                    _ => return Err(StoreError::Integrity),
                };
                let hash = decode_hash(hash)?;
                let matches = query
                    .as_ref()
                    .is_some_and(|q| id.to_lowercase().contains(q.as_str()));
                let item = ContextTool {
                    catalog: k.clone(),
                    tool: CatalogTool {
                        id,
                        schema_hash: hash,
                        action: ToolAction::parse(&action)?,
                    },
                    exposure_version: uint(version)?,
                    mode,
                };
                if mode == ExposureMode::AlwaysExposed {
                    always.push(item);
                } else if matches {
                    demand.push(item);
                }
            }
        }
        tx.commit().await?;
        if always.len() > max_tools {
            return Err(StoreError::CasLimit);
        }
        let room = max_tools - always.len();
        let omitted = demand.len().saturating_sub(room);
        always.extend(demand.into_iter().take(room));
        let fingerprint = fingerprint(&owner_id, session, &identities, &always);
        Ok(ContextToolset {
            uid,
            owner_id,
            session: session.clone(),
            catalogs: keys,
            identities,
            query,
            max_tools,
            observed_ms: now,
            tools: always,
            omitted,
            fingerprint,
        })
    }

    /// Recompute exact exposure selection and validate every caller-supplied
    /// schema before returning any. No silent dropping of mandatory schemas,
    /// no automatic remote fetch, no permission to invoke or export.
    pub async fn materialize_context_toolset<'a>(
        &self,
        uid: u32,
        session: &SessionId,
        selection: &'a ContextToolset,
        bodies: &[&'a str],
        max_bytes: usize,
        now: u64,
    ) -> Result<Vec<ContextToolSchema<'a>>> {
        if uid != selection.uid
            || session != &selection.session
            || now < selection.observed_ms
            || bodies.len() != selection.tools.len()
            || max_bytes == 0
            || max_bytes > MAX_TOTAL_SCHEMA_BYTES
        {
            return Err(StoreError::ExtensionTransition);
        }
        let current = self
            .select_context_toolset(
                uid,
                session,
                &selection.catalogs,
                selection.query.as_deref(),
                selection.max_tools,
                now,
            )
            .await?;
        if current.owner_id != selection.owner_id
            || current.identities != selection.identities
            || current.tools != selection.tools
            || current.omitted != selection.omitted
            || current.fingerprint != selection.fingerprint
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut total = 0usize;
        let mut result = Vec::with_capacity(bodies.len());
        for (tool, body) in selection.tools.iter().zip(bodies.iter().copied()) {
            total = total.checked_add(body.len()).ok_or(StoreError::CasLimit)?;
            if body.is_empty() || body.len() > MAX_SCHEMA_BYTES || total > max_bytes {
                return Err(StoreError::CasLimit);
            }
            let hash: [u8; 32] = Sha256::digest(body.as_bytes()).into();
            if hash != tool.tool.schema_hash {
                return Err(StoreError::ExtensionTransition);
            }
            validate_schema_document(body)?;
            result.push(ContextToolSchema { tool, schema: body });
        }
        Ok(result)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorSchemaDraft {
    pub tool_id: String,
    pub artifact_id: String,
}
/// Physical verified schema bytes, not a provider tool or grant.
pub struct StoredContextToolSchema {
    pub tool: ContextTool,
    schema: String,
}
impl StoredContextToolSchema {
    pub fn schema(&self) -> &str {
        &self.schema
    }
}
#[derive(PartialEq, Eq)]
struct SchemaRef {
    scope: PreferenceScope,
    object: String,
    hash: [u8; 32],
    bytes: u64,
}
fn installation_scope(kind: i64, id: &str) -> Result<PreferenceScope> {
    match kind {
        0 if id == "global" => Ok(PreferenceScope::Global),
        1 => Ok(PreferenceScope::Workspace(
            WorkspaceId::parse(id).map_err(|_| StoreError::Integrity)?,
        )),
        2 => Ok(PreferenceScope::Project(
            ProjectId::parse(id).map_err(|_| StoreError::Integrity)?,
        )),
        _ => Err(StoreError::Integrity),
    }
}
async fn schema_refs_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    selection: &ContextToolset,
    max_bytes: usize,
    now: u64,
) -> Result<Vec<SchemaRef>> {
    if max_bytes == 0 || max_bytes > MAX_TOTAL_SCHEMA_BYTES {
        return Err(StoreError::CasLimit);
    }
    let mut total = 0usize;
    let mut refs = Vec::with_capacity(selection.tools.len());
    for t in &selection.tools {
        let k = &t.catalog;
        let a = &k.account;
        let row:Option<(i64,String,String,Vec<u8>,i64)>=sqlx::query_as("SELECT s.scope_kind,s.scope_id,s.object_ref,s.schema_hash,s.bytes FROM connector_schema_binding s JOIN cas_ref r ON r.owner_id=s.owner_id AND r.scope_kind=s.scope_kind AND r.scope_id=s.scope_id AND r.namespace=s.namespace AND r.object_id=s.object_ref AND r.blob_hash=s.schema_hash WHERE s.owner_id=? AND s.installation_id=? AND s.account_id=? AND s.epoch=? AND s.catalog_no=? AND s.tool_id=? AND r.deleted_ms IS NULL AND s.created_ms<=?")
            .bind(owner).bind(&a.installation).bind(&a.account).bind(int(a.epoch)?).bind(int(k.revision)?).bind(&t.tool.id).bind(int(now)?).fetch_optional(&mut **tx).await?;
        let (kind, id, object, hash, bytes) = row.ok_or(StoreError::ExtensionTransition)?;
        let hash = decode_hash(hash)?;
        if hash != t.tool.schema_hash
            || !valid_id(&object)
            || bytes <= 0
            || bytes > MAX_SCHEMA_BYTES as i64
        {
            return Err(StoreError::Integrity);
        }
        total = total
            .checked_add(bytes as usize)
            .ok_or(StoreError::CasLimit)?;
        if total > max_bytes {
            return Err(StoreError::CasLimit);
        }
        refs.push(SchemaRef {
            scope: installation_scope(kind, &id)?,
            object,
            hash,
            bytes: uint(bytes)?,
        });
    }
    Ok(refs)
}
impl Instance {
    /// Store one exact schema of an already sealed current catalog in the
    /// installation scope. Explicit physical adoption of legacy metadata;
    /// never fabricates a schema from its digest or discovers remotely.
    pub async fn import_connector_schema(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        key: &CatalogKey,
        d: &ConnectorSchemaDraft,
        body: &str,
        now: u64,
        limits: CasPhysicalLimits,
    ) -> Result<()> {
        validate_schema_document(body)?;
        if !valid_id(&d.tool_id)
            || !valid_id(&d.artifact_id)
            || !valid_id(&key.account.installation)
            || !valid_id(&key.account.account)
            || key.account.epoch == 0
            || key.revision == 0
        {
            return Err(StoreError::ExtensionTransition);
        }
        let hash: [u8; 32] = Sha256::digest(body.as_bytes()).into();
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let a = &key.account;
        installation(&mut tx, &owner, scope, &a.installation).await?;
        let epoch = int(a.epoch)?;
        let rev = int(key.revision)?;
        let at = int(now)?;
        let (kind, id) = scope.parts();
        let row:Option<Vec<u8>>=sqlx::query_scalar("SELECT t.schema_hash FROM connector_tool t JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_activation v ON v.owner_id=x.owner_id AND v.installation_id=x.installation_id AND v.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=x.owner_id AND p.installation_id=x.installation_id) WHERE t.owner_id=?1 AND t.installation_id=?2 AND t.account_id=?3 AND t.epoch=?4 AND t.catalog_no=?5 AND t.tool_id=?6 AND c.installation_revision=x.revision_no AND v.recorded_ms<=?7 AND a.revoked_ms IS NULL AND a.bound_ms<=?7 AND z.sealed_ms<=?7 AND c.expires_ms>?7 AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch)")
            .bind(&owner).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(&d.tool_id).bind(at).fetch_optional(&mut *tx).await?;
        if row.as_deref() != Some(hash.as_slice()) {
            return Err(StoreError::ExtensionTransition);
        }
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_schema_binding WHERE owner_id=?1 AND installation_id=?2 AND account_id=?3 AND epoch=?4 AND catalog_no=?5 AND tool_id=?6) OR EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=?1 AND scope_kind=?7 AND scope_id=?8 AND namespace='artifact' AND object_id=?9)")
            .bind(&owner).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(&d.tool_id).bind(kind).bind(id).bind(&d.artifact_id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::ExtensionTransition);
        }
        let object = CasObject {
            namespace: CasNamespace::Artifact,
            id: d.artifact_id.clone(),
        };
        let bytes = body.len() as u64;
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            scope,
            &object,
            VerifiedBlob { hash, bytes },
            now,
            false,
            limits,
            body.as_bytes(),
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO connector_schema_binding(owner_id,installation_id,account_id,epoch,catalog_no,tool_id,scope_kind,scope_id,object_ref,schema_hash,bytes,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&a.installation).bind(&a.account).bind(epoch).bind(rev).bind(&d.tool_id).bind(kind).bind(id).bind(&d.artifact_id).bind(hash.as_slice()).bind(int(bytes)?).bind(at).execute(&mut *tx).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(())
    }
    /// Require every selected schema to have physical binding. Revalidate
    /// session exposure and catalog identity before and after bounded reads.
    pub async fn load_context_toolset(
        &self,
        uid: u32,
        session: &SessionId,
        selection: &ContextToolset,
        max_bytes: usize,
        now: u64,
    ) -> Result<Vec<StoredContextToolSchema>> {
        if uid != selection.uid || session != &selection.session || now < selection.observed_ms {
            return Err(StoreError::ExtensionTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let current = self
            .select_context_toolset(
                uid,
                session,
                &selection.catalogs,
                selection.query.as_deref(),
                selection.max_tools,
                now,
            )
            .await?;
        if current.owner_id != selection.owner_id
            || current.identities != selection.identities
            || current.tools != selection.tools
            || current.omitted != selection.omitted
            || current.fingerprint != selection.fingerprint
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &scope).await?;
        if owner_id != selection.owner_id {
            return Err(StoreError::ExtensionTransition);
        }
        let refs = schema_refs_on(&mut tx, &owner_id, selection, max_bytes, now).await?;
        tx.commit().await?;
        let mut result = Vec::with_capacity(refs.len());
        for (t, r) in selection.tools.iter().zip(&refs) {
            let data = self
                .read_cas_bytes(
                    uid,
                    &r.scope,
                    &CasObject {
                        namespace: CasNamespace::Artifact,
                        id: r.object.clone(),
                    },
                    r.hash,
                    r.bytes,
                )
                .await?;
            if data.len() as u64 != r.bytes {
                return Err(StoreError::Integrity);
            }
            let schema = String::from_utf8(data).map_err(|_| StoreError::ExtensionTransition)?;
            validate_schema_document(&schema)?;
            result.push(StoredContextToolSchema {
                tool: t.clone(),
                schema,
            });
        }
        let current = self
            .select_context_toolset(
                uid,
                session,
                &selection.catalogs,
                selection.query.as_deref(),
                selection.max_tools,
                now,
            )
            .await?;
        if current.owner_id != selection.owner_id
            || current.identities != selection.identities
            || current.tools != selection.tools
            || current.omitted != selection.omitted
            || current.fingerprint != selection.fingerprint
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let current_owner = owner(&mut tx, uid, &scope).await?;
        if current_owner != owner_id
            || schema_refs_on(&mut tx, &current_owner, selection, max_bytes, now).await? != refs
        {
            return Err(StoreError::ExtensionTransition);
        }
        tx.commit().await?;
        Ok(result)
    }
}
