//! Offline installation declarations and selection history. No downloads,
//! installation of executable code, credentials, permission or tool dispatch.
use crate::cas_metadata::{valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionKind {
    Skill,
    Connector,
    Mcp,
    Extension,
}
impl ExtensionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Connector => "connector",
            Self::Mcp => "mcp",
            Self::Extension => "extension",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "skill" => Ok(Self::Skill),
            "connector" => Ok(Self::Connector),
            "mcp" => Ok(Self::Mcp),
            "extension" => Ok(Self::Extension),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionDraft {
    pub id: String,
    pub kind: ExtensionKind,
    pub origin_ref: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionRevisionDraft {
    pub version_label: String,
    pub manifest: ScheduleArtifact,
    pub permissions_hash: [u8; 32],
    pub review_ref: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionSummary {
    pub id: String,
    pub kind: ExtensionKind,
    pub revision: u64,
    pub activation_version: u64,
    pub active_revision: Option<u64>,
    pub retired_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionPage {
    pub records: Vec<ExtensionSummary>,
    pub next: Option<String>,
}
/// Verified reference for an exact currently activated connector revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveConnectorManifest {
    pub installation: String,
    pub revision: u64,
    pub activation: u64,
    pub version_label: String,
    pub manifest_ref: String,
    pub hash: [u8; 32],
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillMode {
    Off,
    Manual,
    Auto,
}
impl SkillMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Manual => "manual",
            Self::Auto => "auto",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "off" => Ok(Self::Off),
            "manual" => Ok(Self::Manual),
            "auto" => Ok(Self::Auto),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSelection {
    pub version: u64,
    pub revision: u64,
    pub mode: SkillMode,
}
pub(super) fn version_after(current: i64, expected: u64) -> Result<i64> {
    if current != int(expected)? {
        return Err(StoreError::ExtensionTransition);
    }
    current.checked_add(1).ok_or(StoreError::IntegerRange)
}
pub(super) async fn installation(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    id: &str,
) -> Result<()> {
    if !valid_id(id) || matches!(scope, PreferenceScope::Session(_)) {
        return Err(StoreError::ExtensionTransition);
    }
    let (kind, sid) = scope.parts();
    let ok:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM extension_installation WHERE owner_id=? AND installation_id=? AND scope_kind=? AND scope_id=? AND retired_ms IS NULL)")
        .bind(owner).bind(id).bind(kind).bind(sid).fetch_one(&mut **tx).await?;
    if ok == 1 {
        Ok(())
    } else {
        Err(StoreError::ExtensionTransition)
    }
}
impl Instance {
    pub async fn record_extension(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        d: &ExtensionDraft,
        now: u64,
    ) -> Result<()> {
        if matches!(scope, PreferenceScope::Session(_))
            || !valid_id(&d.id)
            || !valid_id(&d.origin_ref)
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        sqlx::query("INSERT INTO extension_installation(owner_id,scope_kind,scope_id,installation_id,kind,origin_ref,created_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(&d.id).bind(d.kind.as_str()).bind(&d.origin_ref).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn append_extension_revision(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        expected: u64,
        d: &ExtensionRevisionDraft,
        now: u64,
    ) -> Result<u64> {
        if d.version_label.trim().is_empty()
            || d.version_label.len() > 128
            || d.version_label.chars().any(char::is_control)
            || !valid_id(&d.manifest.id)
            || !valid_hash(&d.manifest.hash)
            || !valid_hash(&d.permissions_hash)
            || !valid_id(&d.review_ref)
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, id).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM extension_revision WHERE owner_id=? AND installation_id=?")
            .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        let next = version_after(current, expected)?;
        let prior:i64=sqlx::query_scalar("SELECT coalesce(max(reviewed_ms),0) FROM extension_revision WHERE owner_id=? AND installation_id=?")
            .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        if int(now)? < prior {
            return Err(StoreError::ExtensionTransition);
        }
        let (kind, sid) = scope.parts();
        sqlx::query("INSERT INTO extension_revision(owner_id,installation_id,scope_kind,scope_id,revision_no,version_label,manifest_ref,manifest_hash,permissions_hash,review_ref,reviewed_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(id).bind(kind).bind(sid).bind(next).bind(&d.version_label).bind(&d.manifest.id)
            .bind(d.manifest.hash.as_slice()).bind(d.permissions_hash.as_slice()).bind(&d.review_ref).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(next)
    }
    /// Activation is a declaration only; None disables the installation.
    pub async fn set_extension_activation(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        expected: u64,
        revision: Option<u64>,
        now: u64,
    ) -> Result<u64> {
        if revision == Some(0) || (expected == 0 && revision.is_none()) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, id).await?;
        let row:Option<(i64,Option<i64>)>=sqlx::query_as("SELECT version_no,revision_no FROM extension_activation WHERE owner_id=? AND installation_id=? ORDER BY version_no DESC LIMIT 1")
            .bind(&owner).bind(id).fetch_optional(&mut *tx).await?;
        let next = version_after(row.as_ref().map_or(0, |r| r.0), expected)?;
        if row.as_ref().is_some_and(|r| r.1.is_none()) && revision.is_none() {
            return Err(StoreError::ExtensionTransition);
        }
        sqlx::query("INSERT INTO extension_activation VALUES(?,?,?,?,?)")
            .bind(&owner)
            .bind(id)
            .bind(next)
            .bind(revision.map(int).transpose()?)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(next)
    }
    /// Retire only disabled installation with revoked accounts (DDL guard).
    pub async fn retire_extension(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        expected_activation: u64,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, id).await?;
        let n=sqlx::query("UPDATE extension_installation SET retired_ms=?1 WHERE owner_id=?2 AND installation_id=?3 AND retired_ms IS NULL AND coalesce((SELECT max(version_no) FROM extension_activation WHERE owner_id=?2 AND installation_id=?3),0)=?4 AND NOT EXISTS(SELECT 1 FROM extension_revision WHERE owner_id=?2 AND installation_id=?3 AND reviewed_ms>?1)")
            .bind(int(now)?).bind(&owner).bind(id).bind(int(expected_activation)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ExtensionTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn list_extensions(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ExtensionPage> {
        if matches!(scope, PreferenceScope::Session(_))
            || !(1..=64).contains(&limit)
            || after.is_some_and(|s| !valid_id(s))
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,String,i64,i64,Option<i64>,Option<i64>)>=sqlx::query_as("SELECT i.installation_id,i.kind,coalesce((SELECT max(r.revision_no) FROM extension_revision r WHERE r.owner_id=i.owner_id AND r.installation_id=i.installation_id),0),coalesce(a.version_no,0),a.revision_no,i.retired_ms FROM extension_installation i LEFT JOIN extension_activation a ON a.owner_id=i.owner_id AND a.installation_id=i.installation_id AND a.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=i.owner_id AND p.installation_id=i.installation_id) WHERE i.owner_id=? AND i.scope_kind=? AND i.scope_id=? AND i.installation_id>? ORDER BY i.installation_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, kind, revision, activation, active, retired) in rows {
            if !valid_id(&id)
                || active.is_some_and(|r| r <= 0 || r > revision || activation == 0)
                || retired.is_some() && active.is_some()
            {
                return Err(StoreError::Integrity);
            }
            records.push(ExtensionSummary {
                id,
                kind: ExtensionKind::parse(&kind)?,
                revision: uint(revision)?,
                activation_version: uint(activation)?,
                active_revision: active.map(uint).transpose()?,
                retired_ms: retired.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ExtensionPage { records, next })
    }
    /// Read the exact current revision, not an arbitrary CAS hash or cached card.
    async fn active_connector_manifest_binding(
        &self, uid: u32, scope: &PreferenceScope, installation_id: &str,
        revision: u64, activation: u64, now: u64,
    ) -> Result<ActiveConnectorManifest> {
        if matches!(scope, PreferenceScope::Session(_)) || !valid_id(installation_id)
            || revision == 0 || activation == 0 || now == 0 {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let principal = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row: Option<(String, String, Vec<u8>, i64)> = sqlx::query_as(
            "SELECT r.version_label,r.manifest_ref,r.manifest_hash,b.bytes
             FROM extension_installation i
             JOIN extension_activation a USING(owner_id,installation_id)
             JOIN extension_revision r ON r.owner_id=i.owner_id AND r.installation_id=i.installation_id AND r.revision_no=a.revision_no
             JOIN cas_ref c ON c.owner_id=r.owner_id AND c.scope_kind=r.scope_kind AND c.scope_id=r.scope_id
                 AND c.namespace='artifact' AND c.object_id=r.manifest_ref AND c.blob_hash=r.manifest_hash
             JOIN cas_blob b ON b.hash=c.blob_hash
             WHERE i.owner_id=?1 AND i.scope_kind=?2 AND i.scope_id=?3 AND i.installation_id=?4
               AND i.kind IN ('connector','mcp') AND i.retired_ms IS NULL AND i.created_ms<=?7
               AND a.revision_no=?5 AND a.version_no=?6 AND a.recorded_ms<=?7 AND r.reviewed_ms<=?7
               AND c.created_ms<=?7 AND b.committed_ms<=?7 AND c.deleted_ms IS NULL
               AND a.version_no=(SELECT max(x.version_no) FROM extension_activation x
                 WHERE x.owner_id=i.owner_id AND x.installation_id=i.installation_id)")
            .bind(&principal).bind(kind).bind(id).bind(installation_id)
            .bind(int(revision)?).bind(int(activation)?).bind(int(now)?)
            .fetch_optional(&mut *tx).await?;
        let (version_label, manifest_ref, hash, bytes) = row.ok_or(StoreError::ExtensionTransition)?;
        if !valid_id(&manifest_ref) || version_label.is_empty() || version_label.len()>128 {
            return Err(StoreError::Integrity);
        }
        let hash = crate::cas_metadata::decode_hash(hash)?;
        let bytes = uint(bytes)?;
        tx.commit().await?;
        Ok(ActiveConnectorManifest { installation: installation_id.into(), revision, activation,
            version_label, manifest_ref, hash, bytes })
    }

    /// The caller still decodes the canonical marketplace format. No OAuth,
    /// permission, account restoration, or execution authority is returned.
    pub async fn read_active_connector_manifest(
        &self, uid: u32, scope: &PreferenceScope, installation_id: &str,
        revision: u64, activation: u64, now: u64,
    ) -> Result<(ActiveConnectorManifest, Vec<u8>)> {
        const MAX_BYTES: u64 = 16 * 1024;
        let before = self.active_connector_manifest_binding(uid, scope, installation_id, revision, activation, now).await?;
        if before.bytes == 0 || before.bytes > MAX_BYTES { return Err(StoreError::CasLimit); }
        let raw = self.read_cas_bytes(uid, scope, &crate::CasObject {
            namespace: crate::CasNamespace::Artifact, id: before.manifest_ref.clone()
        }, before.hash, MAX_BYTES).await?;
        let after = self.active_connector_manifest_binding(uid, scope, installation_id, revision, activation, now).await?;
        if before != after || raw.len() as u64 != before.bytes {
            return Err(StoreError::ExtensionTransition);
        }
        Ok((before, raw))
    }

    /// Exact-scope skill choice. The trigger checks ancestry and active revision.
    pub async fn set_skill_selection(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        expected: u64,
        revision: u64,
        mode: SkillMode,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(id) || revision == 0 {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, sid) = scope.parts();
        let row:Option<(i64,i64)>=sqlx::query_as("SELECT version_no,recorded_ms FROM skill_selection_revision WHERE owner_id=? AND scope_kind=? AND scope_id=? AND installation_id=? ORDER BY version_no DESC LIMIT 1")
            .bind(&owner).bind(kind).bind(sid).bind(id).fetch_optional(&mut *tx).await?;
        let next = version_after(row.map_or(0, |r| r.0), expected)?;
        let at = int(now)?;
        if row.is_some_and(|r| at < r.1) {
            return Err(StoreError::ExtensionTransition);
        }
        let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM extension_installation i JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=i.scope_kind AND s.id=i.scope_id WHERE i.owner_id=? AND i.installation_id=? AND s.live=1)").bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        if live != 1 {
            return Err(StoreError::ExtensionTransition);
        }
        sqlx::query("INSERT INTO skill_selection_revision VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(kind)
            .bind(sid)
            .bind(id)
            .bind(next)
            .bind(int(revision)?)
            .bind(mode.as_str())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(next)
    }
    /// No inheritance or runtime selection. Stale revision/disabled installation
    /// produces None; no fallback to another selection or scope.
    pub async fn current_skill_selection(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        now: u64,
    ) -> Result<Option<SkillSelection>> {
        if !valid_id(id) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, sid) = scope.parts();
        let row:Option<(i64,i64,String)>=sqlx::query_as("SELECT s.version_no,s.revision_no,s.mode FROM skill_selection_revision s JOIN extension_current_revision c USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN owner_preference_scope target ON target.owner_id=s.owner_id AND target.kind=s.scope_kind AND target.id=s.scope_id JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id WHERE s.owner_id=?1 AND s.scope_kind=?2 AND s.scope_id=?3 AND s.installation_id=?4 AND s.recorded_ms<=?5 AND source.live=1 AND c.revision_no=s.revision_no AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND s.version_no=(SELECT max(p.version_no) FROM skill_selection_revision p WHERE p.owner_id=s.owner_id AND p.scope_kind=s.scope_kind AND p.scope_id=s.scope_id AND p.installation_id=s.installation_id)")
            .bind(&owner).bind(kind).bind(sid).bind(id).bind(int(now)?).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(v, r, m)| {
                Ok::<_, StoreError>(SkillSelection {
                    version: uint(v)?,
                    revision: uint(r)?,
                    mode: SkillMode::parse(&m)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
}
