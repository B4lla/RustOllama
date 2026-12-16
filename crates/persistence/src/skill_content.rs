//! Physical SKILL.md revision import and exact session-local loading.
//! Strict flat frontmatter profile only; not a general YAML parser.
//! Markdown is untrusted data. No scripts, assets, commands or grants.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::extension_metadata::{installation, version_after};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, ExtensionRevisionDraft, Instance, PreferenceScope,
    Result, SkillMode, StoreError, VerifiedBlob,
};
use ai_domain::{ProjectId, SessionId, WorkspaceId};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

const MAX_SKILL_BYTES: u64 = 256 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDocumentMetadata {
    pub name: String,
    pub description: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillLoadMode {
    Manual,
    Suggested,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillContentKey {
    pub installation: String,
    pub revision: u64,
    pub activation_version: u64,
    pub selection_version: u64,
    pub manifest_hash: [u8; 32],
    owner_id: String,
    session: SessionId,
}
/// Plaintext is not Debug/Clone/serde.
pub struct SkillContent {
    key: SkillContentKey,
    metadata: SkillDocumentMetadata,
    source: String,
}
impl SkillContent {
    pub fn key(&self) -> &SkillContentKey {
        &self.key
    }
    pub fn metadata(&self) -> &SkillDocumentMetadata {
        &self.metadata
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}
fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
/// Accept an intentionally narrow interoperable frontmatter subset:
/// exactly name and description, one line per field, double quoted JSON
/// strings or restricted plain scalars. Fail closed on all other YAML.
fn scalar(raw: &str) -> Result<String> {
    if raw.starts_with('"') {
        return serde_json::from_str::<String>(raw).map_err(|_| StoreError::ExtensionTransition);
    }
    if !raw.chars().next().is_some_and(char::is_alphabetic)
        || raw.trim() != raw
        || raw.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    ':' | '#'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '&'
                        | '*'
                        | '!'
                        | '|'
                        | '>'
                        | '\''
                        | '"'
                        | '%'
                        | '@'
                        | '`'
                )
        })
        || matches!(
            raw.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        )
    {
        return Err(StoreError::ExtensionTransition);
    }
    Ok(raw.to_owned())
}
pub fn parse_flat_skill_document(source: &str) -> Result<SkillDocumentMetadata> {
    if source.is_empty()
        || source.len() as u64 > MAX_SKILL_BYTES
        || source
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(StoreError::ExtensionTransition);
    }
    let mut lines = source.lines();
    if lines.next() != Some("---") {
        return Err(StoreError::ExtensionTransition);
    }
    let mut name = None;
    let mut description = None;
    let mut closed = false;
    for line in lines.by_ref() {
        if line == "---" {
            closed = true;
            break;
        }
        let (key, raw) = line
            .split_once(": ")
            .ok_or(StoreError::ExtensionTransition)?;
        let value = scalar(raw)?;
        match key {
            "name" if name.is_none() && name_ok(&value) => name = Some(value),
            "description"
                if description.is_none()
                    && !value.trim().is_empty()
                    && value.len() <= 1024
                    && !value.chars().any(char::is_control) =>
            {
                description = Some(value)
            }
            _ => return Err(StoreError::ExtensionTransition),
        }
    }
    if !closed || !lines.any(|l| !l.trim().is_empty()) {
        return Err(StoreError::ExtensionTransition);
    }
    Ok(SkillDocumentMetadata {
        name: name.ok_or(StoreError::ExtensionTransition)?,
        description: description.ok_or(StoreError::ExtensionTransition)?,
    })
}
struct Binding {
    key: SkillContentKey,
    scope: PreferenceScope,
    manifest: String,
    bytes: u64,
    mode: SkillMode,
}
async fn binding_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    id: &str,
    now: u64,
) -> Result<Binding> {
    let row:Option<(i64,i64,i64,String,i64,String,String,Vec<u8>,i64)>=sqlx::query_as(
        "SELECT r.revision_no,a.version_no,s.version_no,s.mode,i.scope_kind,i.scope_id,r.manifest_ref,r.manifest_hash,b.bytes FROM skill_selection_revision s JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_activation a USING(owner_id,installation_id) JOIN extension_revision r ON r.owner_id=i.owner_id AND r.installation_id=i.installation_id AND r.revision_no=a.revision_no JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id JOIN owner_preference_scope target ON target.owner_id=s.owner_id AND target.kind=s.scope_kind AND target.id=s.scope_id JOIN cas_blob b ON b.hash=r.manifest_hash JOIN cas_ref c ON c.owner_id=r.owner_id AND c.scope_kind=r.scope_kind AND c.scope_id=r.scope_id AND c.namespace='artifact' AND c.object_id=r.manifest_ref AND c.blob_hash=r.manifest_hash WHERE s.owner_id=?1 AND s.scope_kind=3 AND s.scope_id=?2 AND s.installation_id=?3 AND i.kind='skill' AND i.retired_ms IS NULL AND source.live=1 AND target.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=target.workspace_id) OR (i.scope_kind=2 AND i.scope_id=target.project_id)) AND a.version_no=(SELECT max(p.version_no) FROM extension_activation p WHERE p.owner_id=a.owner_id AND p.installation_id=a.installation_id) AND s.version_no=(SELECT max(p.version_no) FROM skill_selection_revision p WHERE p.owner_id=s.owner_id AND p.scope_kind=s.scope_kind AND p.scope_id=s.scope_id AND p.installation_id=s.installation_id) AND s.revision_no=r.revision_no AND s.mode<>'off' AND s.recorded_ms<=?4 AND a.recorded_ms<=?4 AND r.reviewed_ms<=?4 AND c.deleted_ms IS NULL")
        .bind(owner).bind(session.as_str()).bind(id).bind(int(now)?).fetch_optional(&mut **tx).await?;
    let (rev, active, selection, mode, kind, scope, manifest, hash, bytes) =
        row.ok_or(StoreError::ExtensionTransition)?;
    if rev <= 0 || active <= 0 || selection <= 0 || !valid_id(&manifest) || bytes <= 0 {
        return Err(StoreError::Integrity);
    }
    let scope = match kind {
        0 if scope == "global" => PreferenceScope::Global,
        1 => PreferenceScope::Workspace(
            WorkspaceId::parse(&scope).map_err(|_| StoreError::Integrity)?,
        ),
        2 => PreferenceScope::Project(ProjectId::parse(&scope).map_err(|_| StoreError::Integrity)?),
        _ => return Err(StoreError::Integrity),
    };
    let mode = match mode.as_str() {
        "manual" => SkillMode::Manual,
        "auto" => SkillMode::Auto,
        _ => return Err(StoreError::Integrity),
    };
    Ok(Binding {
        key: SkillContentKey {
            installation: id.into(),
            revision: uint(rev)?,
            activation_version: uint(active)?,
            selection_version: uint(selection)?,
            manifest_hash: decode_hash(hash)?,
            owner_id: owner.into(),
            session: session.clone(),
        },
        scope,
        manifest,
        bytes: uint(bytes)?,
        mode,
    })
}
impl Instance {
    /// Import exact reviewed SKILL.md as the immutable revision manifest.
    /// CAS reference and revision commit together. No automatic activation.
    pub async fn import_skill_revision(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        id: &str,
        expected: u64,
        d: &ExtensionRevisionDraft,
        source: &str,
        now: u64,
        limits: CasPhysicalLimits,
    ) -> Result<u64> {
        parse_flat_skill_document(source)?;
        let hash: [u8; 32] = Sha256::digest(source.as_bytes()).into();
        if hash != d.manifest.hash
            || !valid_id(&d.manifest.id)
            || !valid_hash(&d.permissions_hash)
            || !valid_id(&d.review_ref)
            || d.version_label.trim().is_empty()
            || d.version_label.len() > 128
            || d.version_label.chars().any(char::is_control)
        {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        installation(&mut tx, &owner, scope, id).await?;
        let kind: String = sqlx::query_scalar(
            "SELECT kind FROM extension_installation WHERE owner_id=? AND installation_id=?",
        )
        .bind(&owner)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if kind != "skill" {
            return Err(StoreError::ExtensionTransition);
        }
        let (current,prior):(i64,i64)=sqlx::query_as("SELECT coalesce(max(revision_no),0),coalesce(max(reviewed_ms),0) FROM extension_revision WHERE owner_id=? AND installation_id=?")
            .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        let next = version_after(current, expected)?;
        let at = int(now)?;
        if at < prior {
            return Err(StoreError::ExtensionTransition);
        }
        let (kind, sid) = scope.parts();
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace='artifact' AND object_id=?)")
            .bind(&owner).bind(kind).bind(sid).bind(&d.manifest.id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::ExtensionTransition);
        }
        let object = CasObject {
            namespace: CasNamespace::Artifact,
            id: d.manifest.id.clone(),
        };
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            scope,
            &object,
            VerifiedBlob {
                hash,
                bytes: source.len() as u64,
            },
            now,
            false,
            limits,
            source.as_bytes(),
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO extension_revision(owner_id,installation_id,scope_kind,scope_id,revision_no,version_label,manifest_ref,manifest_hash,permissions_hash,review_ref,reviewed_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(id).bind(kind).bind(sid).bind(next).bind(&d.version_label).bind(&d.manifest.id).bind(hash.as_slice()).bind(d.permissions_hash.as_slice()).bind(&d.review_ref).bind(at).execute(&mut *tx).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        uint(next)
    }
    /// Metadata-only handle; actual source is checked at load.
    pub async fn current_skill_content_key(
        &self,
        uid: u32,
        session: &SessionId,
        id: &str,
        now: u64,
    ) -> Result<SkillContentKey> {
        if !valid_id(id) {
            return Err(StoreError::ExtensionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let binding = binding_on(&mut tx, &owner, session, id, now).await?;
        tx.commit().await?;
        Ok(binding.key)
    }
    pub async fn load_skill_content(
        &self,
        uid: u32,
        session: &SessionId,
        key: &SkillContentKey,
        mode: SkillLoadMode,
        max_bytes: u64,
        now: u64,
    ) -> Result<SkillContent> {
        if !valid_id(&key.installation) || max_bytes == 0 || max_bytes > MAX_SKILL_BYTES {
            return Err(StoreError::ExtensionTransition);
        }
        let target = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &target).await?;
        let b = binding_on(&mut tx, &owner_id, session, &key.installation, now).await?;
        if &b.key != key || (mode == SkillLoadMode::Suggested && b.mode != SkillMode::Auto) {
            return Err(StoreError::ExtensionTransition);
        }
        if b.bytes > max_bytes {
            return Err(StoreError::CasLimit);
        }
        tx.commit().await?;
        let data = self
            .read_cas_bytes(
                uid,
                &b.scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: b.manifest.clone(),
                },
                key.manifest_hash,
                max_bytes,
            )
            .await?;
        if data.len() as u64 != b.bytes {
            return Err(StoreError::Integrity);
        }
        let source = String::from_utf8(data).map_err(|_| StoreError::ExtensionTransition)?;
        let metadata = parse_flat_skill_document(&source)?;
        let mut tx = self.pool.begin().await?;
        let current_owner = owner(&mut tx, uid, &target).await?;
        let current = binding_on(&mut tx, &current_owner, session, &key.installation, now).await?;
        if current_owner != owner_id
            || current.key != b.key
            || current.mode != b.mode
            || current.scope != b.scope
            || current.manifest != b.manifest
            || current.bytes != b.bytes
        {
            return Err(StoreError::ExtensionTransition);
        }
        tx.commit().await?;
        Ok(SkillContent {
            key: key.clone(),
            metadata,
            source,
        })
    }
}
