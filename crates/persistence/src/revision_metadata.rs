//! Immutable model and workspace manifest references. No model import, file
//! mutation, checkout, branch merge, remote sync or physical snapshot.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};
use ai_domain::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRevisionRecord {
    pub model_id: String,
    pub revision: u64,
    pub created_ms: u64,
    pub manifest: ScheduleArtifact,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRevisionPage {
    pub records: Vec<ModelRevisionRecord>,
    pub next: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTagTarget {
    pub model_id: String,
    pub revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTagRecord {
    pub version: u64,
    pub target: Option<ModelTagTarget>,
    pub recorded_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTagPage {
    pub records: Vec<ModelTagRecord>,
    pub next: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceHead {
    pub id: String,
    pub epoch: u64,
    pub sequence: u64,
}
/// Exact workspace revision, including identity even if bytes are unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSnapshot {
    pub workspace_id: String,
    pub head: WorkspaceHead,
    pub manifest_hash: [u8; 32],
}

pub(super) async fn current_workspace_snapshot_on(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
) -> Result<Option<WorkspaceSnapshot>> {
    let (kind, id) = scope.parts();
    let row:Option<(String,String,i64,i64,Vec<u8>)>=sqlx::query_as("SELECT w.workspace_id,w.revision_id,w.epoch,w.seq,w.manifest_hash FROM owner_preference_scope s JOIN workspace_revision w ON w.owner_id=s.owner_id AND w.workspace_id=s.workspace_id WHERE s.owner_id=? AND s.kind=? AND s.id=? AND s.live=1 ORDER BY w.epoch DESC,w.seq DESC LIMIT 1")
        .bind(owner).bind(kind).bind(id).fetch_optional(&mut **tx).await?;
    row.map(|(workspace_id, rev, epoch, seq, hash)| {
        if !valid_id(&workspace_id) {
            return Err(StoreError::Integrity);
        }
        Ok(WorkspaceSnapshot {
            workspace_id,
            head: read_head(rev, epoch, seq)?,
            manifest_hash: decode_hash(hash)?,
        })
    })
    .transpose()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRevisionRecord {
    pub head: WorkspaceHead,
    pub parent: Option<String>,
    pub created_ms: u64,
    pub manifest: ScheduleArtifact,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRevisionPage {
    pub records: Vec<WorkspaceRevisionRecord>,
    pub next: Option<u64>,
}

fn manifest_ok(a: &ScheduleArtifact) -> bool {
    valid_id(&a.id) && valid_hash(&a.hash)
}
fn tag_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn read_manifest(id: String, hash: Vec<u8>) -> Result<ScheduleArtifact> {
    if !valid_id(&id) {
        return Err(StoreError::Integrity);
    }
    Ok(ScheduleArtifact {
        id,
        hash: decode_hash(hash)?,
    })
}
fn read_head(id: String, epoch: i64, seq: i64) -> Result<WorkspaceHead> {
    if !valid_id(&id) || epoch <= 0 || seq <= 0 {
        return Err(StoreError::Integrity);
    }
    Ok(WorkspaceHead {
        id,
        epoch: uint(epoch)?,
        sequence: uint(seq)?,
    })
}
fn read_tag(
    version: i64,
    model: Option<String>,
    revision: Option<i64>,
    at: i64,
) -> Result<ModelTagRecord> {
    if version <= 0 {
        return Err(StoreError::Integrity);
    }
    let target = match (model, revision) {
        (None, None) if version > 1 => None,
        (Some(model_id), Some(rev)) if valid_id(&model_id) && rev > 0 => Some(ModelTagTarget {
            model_id,
            revision: uint(rev)?,
        }),
        _ => return Err(StoreError::Integrity),
    };
    Ok(ModelTagRecord {
        version: uint(version)?,
        target,
        recorded_ms: uint(at)?,
    })
}
impl Instance {
    pub async fn current_workspace_snapshot(
        &self,
        uid: u32,
        scope: &PreferenceScope,
    ) -> Result<Option<WorkspaceSnapshot>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let result = current_workspace_snapshot_on(&mut tx, &owner, scope).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// Append exactly after the observed model revision (0 creates identity).
    /// Manifest must already exist as global model CAS metadata.
    pub async fn append_model_revision(
        &mut self,
        uid: u32,
        model: &str,
        expected: u64,
        manifest: &ScheduleArtifact,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(model) || !manifest_ok(manifest) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM model_revision WHERE owner_id=? AND model_id=?")
            .bind(&owner).bind(model).fetch_one(&mut *tx).await?;
        if current != int(expected)? {
            return Err(StoreError::RevisionTransition);
        }
        let next = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO model_revision(owner_id,model_id,revision_no,created_ms,manifest_ref,manifest_hash) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(model).bind(next).bind(int(now)?).bind(&manifest.id).bind(manifest.hash.as_slice()).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(next)
    }

    /// Append tag binding or removal (None) with exact version precondition.
    /// A removed tag retains its version and cannot be recreated as version 1.
    pub async fn append_model_tag(
        &mut self,
        uid: u32,
        tag: &str,
        expected: u64,
        target: Option<&ModelTagTarget>,
        now: u64,
    ) -> Result<u64> {
        if !tag_ok(tag)
            || target.is_some_and(|t| !valid_id(&t.model_id) || t.revision == 0)
            || (expected == 0 && target.is_none())
        {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current:Option<(i64,Option<String>,Option<i64>)>=sqlx::query_as("SELECT version,model_id,revision_no FROM model_tag_revision WHERE owner_id=? AND tag=? ORDER BY version DESC LIMIT 1")
            .bind(&owner).bind(tag).fetch_optional(&mut *tx).await?;
        let observed = current.as_ref().map_or(0, |r| r.0);
        if observed != int(expected)?
            || current
                .as_ref()
                .is_some_and(|r| r.1.is_none() && target.is_none())
        {
            return Err(StoreError::RevisionTransition);
        }
        let next = observed.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO model_tag_revision(owner_id,tag,version,model_id,revision_no,recorded_ms) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(tag).bind(next).bind(target.map(|t|t.model_id.as_str()))
            .bind(target.map(|t|int(t.revision)).transpose()?).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(next)
    }

    pub async fn list_model_revisions(
        &self,
        uid: u32,
        model: &str,
        after: u64,
        limit: u32,
    ) -> Result<ModelRevisionPage> {
        if !valid_id(model) || !(1..=64).contains(&limit) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let rows:Vec<(i64,i64,String,Vec<u8>)>=sqlx::query_as("SELECT revision_no,created_ms,manifest_ref,manifest_hash FROM model_revision WHERE owner_id=? AND model_id=? AND revision_no>? ORDER BY revision_no LIMIT ?")
            .bind(&owner).bind(model).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut prior = after;
        for (revision, created, id, hash) in rows {
            let revision = uint(revision)?;
            if prior.checked_add(1) != Some(revision) {
                return Err(StoreError::Integrity);
            }
            prior = revision;
            records.push(ModelRevisionRecord {
                model_id: model.into(),
                revision,
                created_ms: uint(created)?,
                manifest: read_manifest(id, hash)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.revision)
        } else {
            None
        };
        tx.commit().await?;
        Ok(ModelRevisionPage { records, next })
    }

    /// Current tag state includes removal rather than confusing it with absence.
    pub async fn current_model_tag(&self, uid: u32, tag: &str) -> Result<Option<ModelTagRecord>> {
        if !tag_ok(tag) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let row:Option<(i64,Option<String>,Option<i64>,i64)>=sqlx::query_as("SELECT version,model_id,revision_no,recorded_ms FROM model_tag_revision WHERE owner_id=? AND tag=? ORDER BY version DESC LIMIT 1")
            .bind(&owner).bind(tag).fetch_optional(&mut *tx).await?;
        let result = row.map(|(v, m, r, t)| read_tag(v, m, r, t)).transpose()?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn list_model_tag_history(
        &self,
        uid: u32,
        tag: &str,
        after: u64,
        limit: u32,
    ) -> Result<ModelTagPage> {
        if !tag_ok(tag) || !(1..=64).contains(&limit) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let rows:Vec<(i64,Option<String>,Option<i64>,i64)>=sqlx::query_as("SELECT version,model_id,revision_no,recorded_ms FROM model_tag_revision WHERE owner_id=? AND tag=? AND version>? ORDER BY version LIMIT ?")
            .bind(&owner).bind(tag).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut prior = after;
        for (v, m, r, t) in rows {
            let row = read_tag(v, m, r, t)?;
            if prior.checked_add(1) != Some(row.version) {
                return Err(StoreError::Integrity);
            }
            prior = row.version;
            records.push(row);
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.version)
        } else {
            None
        };
        tx.commit().await?;
        Ok(ModelTagPage { records, next })
    }

    /// Immutable linear manifest history. First append creates epoch 1;
    /// subsequent append requires the exact full current head. Explicit epoch
    /// reset is metadata only and never performs a checkout or overwrites files.
    pub async fn append_workspace_revision(
        &mut self,
        uid: u32,
        workspace: &WorkspaceId,
        expected: Option<&WorkspaceHead>,
        new_id: &str,
        new_epoch: bool,
        manifest: &ScheduleArtifact,
        now: u64,
    ) -> Result<WorkspaceHead> {
        if !valid_id(new_id) || !manifest_ok(manifest) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(workspace.clone())).await?;
        let row:Option<(String,i64,i64)>=sqlx::query_as("SELECT revision_id,epoch,seq FROM workspace_revision WHERE owner_id=? AND workspace_id=? ORDER BY epoch DESC,seq DESC LIMIT 1")
            .bind(&owner).bind(workspace.as_str()).fetch_optional(&mut *tx).await?;
        let head = row.map(|(id, e, s)| read_head(id, e, s)).transpose()?;
        if head.as_ref() != expected {
            return Err(StoreError::RevisionTransition);
        }
        let (epoch, seq, parent) = match head.as_ref() {
            None if !new_epoch => (1, 1, None),
            None => return Err(StoreError::RevisionTransition),
            Some(h) if new_epoch => (
                h.epoch.checked_add(1).ok_or(StoreError::IntegerRange)?,
                1,
                None,
            ),
            Some(h) => (
                h.epoch,
                h.sequence.checked_add(1).ok_or(StoreError::IntegerRange)?,
                Some(h.id.as_str()),
            ),
        };
        sqlx::query("INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,parent_id,created_ms,manifest_ref,manifest_hash) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(workspace.as_str()).bind(new_id).bind(int(epoch)?).bind(int(seq)?).bind(parent).bind(int(now)?)
            .bind(&manifest.id).bind(manifest.hash.as_slice()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(WorkspaceHead {
            id: new_id.into(),
            epoch,
            sequence: seq,
        })
    }

    pub async fn workspace_revision_head(
        &self,
        uid: u32,
        workspace: &WorkspaceId,
    ) -> Result<Option<WorkspaceHead>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(workspace.clone())).await?;
        let row:Option<(String,i64,i64)>=sqlx::query_as("SELECT revision_id,epoch,seq FROM workspace_revision WHERE owner_id=? AND workspace_id=? ORDER BY epoch DESC,seq DESC LIMIT 1")
            .bind(&owner).bind(workspace.as_str()).fetch_optional(&mut *tx).await?;
        let result = row.map(|(id, e, s)| read_head(id, e, s)).transpose()?;
        tx.commit().await?;
        Ok(result)
    }

    /// Keyset page of one epoch; an epoch is not a Git branch or snapshot proof.
    pub async fn list_workspace_revisions(
        &self,
        uid: u32,
        workspace: &WorkspaceId,
        epoch: u64,
        after: u64,
        limit: u32,
    ) -> Result<WorkspaceRevisionPage> {
        if epoch == 0 || !(1..=64).contains(&limit) {
            return Err(StoreError::RevisionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Workspace(workspace.clone())).await?;
        let rows:Vec<(String,i64,Option<String>,i64,String,Vec<u8>)>=sqlx::query_as("SELECT revision_id,seq,parent_id,created_ms,manifest_ref,manifest_hash FROM workspace_revision WHERE owner_id=? AND workspace_id=? AND epoch=? AND seq>? ORDER BY seq LIMIT ?")
            .bind(&owner).bind(workspace.as_str()).bind(int(epoch)?).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut prior = after;
        for (id, seq, parent, created, manifest, hash) in rows {
            let head = read_head(id, int(epoch)?, seq)?;
            if prior.checked_add(1) != Some(head.sequence)
                || (head.sequence == 1) != parent.is_none()
                || parent.as_ref().is_some_and(|p| !valid_id(p))
            {
                return Err(StoreError::Integrity);
            }
            prior = head.sequence;
            records.push(WorkspaceRevisionRecord {
                head,
                parent,
                created_ms: uint(created)?,
                manifest: read_manifest(manifest, hash)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.head.sequence)
        } else {
            None
        };
        tx.commit().await?;
        Ok(WorkspaceRevisionPage { records, next })
    }
}
