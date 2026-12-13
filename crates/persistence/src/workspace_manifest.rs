//! Managed single-root workspace manifests, scoped CAS verification and pure
//! diff/overlay review. No filesystem traversal, network, grants or apply.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, PreferenceScope, Result,
    ScheduleArtifact, StoreError, VerifiedBlob, WorkspaceHead, WorkspaceSnapshot,
};
use ai_domain::{ProjectId, WorkspaceId};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const MAX_FILES: usize = 4096;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceManifestLimits {
    pub max_files: u32,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceFile {
    pub path: String,
    pub object_id: String,
    pub sha256: [u8; 32],
    pub bytes: u64,
    pub executable: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceRootFence {
    pub root_id: String,
    pub revision: u64,
    pub identity_hash: [u8; 32],
    pub policy_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWorkspaceManifest {
    pub snapshot: WorkspaceSnapshot,
    pub project: ProjectId,
    pub root: WorkspaceRootFence,
    pub manifest: ScheduleArtifact,
    pub total_bytes: u64,
    pub files: Vec<WorkspaceFile>,
}
/// Exact saved revision and root for a metadata-only inventory page.
pub struct WorkspaceFileReferenceQuery<'a> {
    pub project: &'a ProjectId,
    pub workspace: &'a WorkspaceId,
    pub snapshot: &'a WorkspaceSnapshot,
    pub root: &'a WorkspaceRootFence,
    pub after_ordinal: u32,
    pub limit: u32,
    pub now_ms: u64,
}

pub struct WorkspaceFileReferencePage {
    pub files: Vec<WorkspaceFile>,
    pub next: Option<u32>,
}

#[derive(Serialize)]
struct Wire<'a> {
    version: u32,
    project: &'a str,
    workspace: &'a str,
    revision: &'a str,
    epoch: u64,
    sequence: u64,
    root: &'a WorkspaceRootFence,
    files: &'a [WorkspaceFile],
}
pub(super) fn encode(
    project: &ProjectId,
    workspace: &WorkspaceId,
    head: &WorkspaceHead,
    root: &WorkspaceRootFence,
    files: &[WorkspaceFile],
) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&Wire {
        version: 1,
        project: project.as_str(),
        workspace: workspace.as_str(),
        revision: &head.id,
        epoch: head.epoch,
        sequence: head.sequence,
        root,
        files,
    })
    .map_err(|_| StoreError::SyncTransition)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(StoreError::SyncTransition);
    }
    Ok(bytes)
}
fn check_root(root: &WorkspaceRootFence) -> Result<()> {
    if !valid_id(&root.root_id)
        || root.revision == 0
        || !valid_hash(&root.identity_hash)
        || !valid_hash(&root.policy_hash)
    {
        return Err(StoreError::SyncTransition);
    }
    Ok(())
}
// Deliberately narrower than platform path support: ASCII portable profile,
// regular files only, no hidden components, known secret/build exclusions.
fn path_ok(path: &str) -> bool {
    if path.is_empty() || path.len() > 1024 || !path.is_ascii() {
        return false;
    }
    path.split('/').all(|name| {
        if name.is_empty()
            || name.len() > 255
            || name.starts_with('.')
            || name.ends_with(['.', ' '])
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _-.".contains(&b))
        {
            return false;
        }
        let lower = name.to_ascii_lowercase();
        let stem = lower
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        if matches!(stem, "con" | "prn" | "aux" | "nul" | "conin" | "conout")
            || ((stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return false;
        }
        !matches!(
            lower.as_str(),
            "node_modules"
                | "target"
                | "build"
                | "dist"
                | "venv"
                | "__pycache__"
                | "credentials"
                | "secrets"
                | "id_rsa"
                | "id_ed25519"
        ) && ![".pem", ".key", ".pfx", ".p12", ".kdbx", ".env"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    })
}
fn validate_files(files: &[WorkspaceFile], limits: WorkspaceManifestLimits) -> Result<u64> {
    if !(1..=MAX_FILES as u32).contains(&limits.max_files)
        || limits.max_file_bytes == 0
        || limits.max_total_bytes == 0
        || files.len() > limits.max_files as usize
        || files.windows(2).any(|p| p[0].path >= p[1].path)
    {
        return Err(StoreError::SyncTransition);
    }
    let mut prefixes: BTreeMap<String, String> = BTreeMap::new();
    let mut file_paths = BTreeSet::new();
    let mut total = 0u64;
    for file in files {
        if !path_ok(&file.path)
            || !valid_id(&file.object_id)
            || !valid_hash(&file.sha256)
            || file.bytes > limits.max_file_bytes
        {
            return Err(StoreError::SyncTransition);
        }
        total = total
            .checked_add(file.bytes)
            .ok_or(StoreError::IntegerRange)?;
        if total > limits.max_total_bytes {
            return Err(StoreError::SyncTransition);
        }
        let mut path = String::new();
        for part in file.path.split('/') {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            let folded = path.to_ascii_lowercase();
            if prefixes.get(&folded).is_some_and(|old| old != &path) {
                return Err(StoreError::SyncTransition);
            }
            prefixes.insert(folded.clone(), path.clone());
            if path != file.path && file_paths.contains(&folded) {
                return Err(StoreError::SyncTransition);
            }
            if path == file.path && !file_paths.insert(folded) {
                return Err(StoreError::SyncTransition);
            }
        }
    }
    int(total)?;
    Ok(total)
}
pub(super) async fn root_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    p: &ProjectId,
    w: &WorkspaceId,
    root: &WorkspaceRootFence,
    now: u64,
) -> Result<String> {
    check_root(root)?;
    let owner = owner(tx, uid, &PreferenceScope::Project(p.clone())).await?;
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM project_root_revision r JOIN owner_project p USING(owner_id,project_id) JOIN owner_preference_scope s ON s.owner_id=p.owner_id AND s.kind=1 AND s.id=p.workspace_id AND s.live=1 WHERE r.owner_id=?1 AND r.project_id=?2 AND p.workspace_id=?3 AND r.root_id=?4 AND r.revision_no=?5 AND r.root_identity_hash=?6 AND r.policy_hash=?7 AND r.recorded_ms<=?8 AND r.retired=0 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id))")
        .bind(&owner).bind(p.as_str()).bind(w.as_str()).bind(&root.root_id).bind(int(root.revision)?).bind(root.identity_hash.as_slice()).bind(root.policy_hash.as_slice()).bind(int(now)?).fetch_one(&mut **tx).await?;
    if n != 1 {
        return Err(StoreError::SyncTransition);
    }
    Ok(owner)
}
pub(super) async fn head_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    w: &WorkspaceId,
) -> Result<Option<WorkspaceHead>> {
    let row:Option<(String,i64,i64)>=sqlx::query_as("SELECT revision_id,epoch,seq FROM workspace_revision WHERE owner_id=? AND workspace_id=? ORDER BY epoch DESC,seq DESC LIMIT 1")
        .bind(owner).bind(w.as_str()).fetch_optional(&mut **tx).await?;
    row.map(|(id, e, s)| {
        Ok(WorkspaceHead {
            id,
            epoch: uint(e)?,
            sequence: uint(s)?,
        })
    })
    .transpose()
}
async fn refs_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    w: &WorkspaceId,
    files: &[WorkspaceFile],
    at: u64,
) -> Result<()> {
    for f in files {
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref c JOIN cas_blob b ON b.hash=c.blob_hash WHERE c.owner_id=? AND c.scope_kind=1 AND c.scope_id=? AND c.namespace='artifact' AND c.object_id=? AND c.blob_hash=? AND c.deleted_ms IS NULL AND c.created_ms<=? AND b.bytes=?)")
            .bind(owner).bind(w.as_str()).bind(&f.object_id).bind(f.sha256.as_slice()).bind(int(at)?).bind(int(f.bytes)?).fetch_one(&mut **tx).await?;
        if n != 1 {
            return Err(StoreError::SyncTransition);
        }
    }
    Ok(())
}
pub(super) async fn load_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    p: &ProjectId,
    w: &WorkspaceId,
    revision: &str,
    root: &WorkspaceRootFence,
    now: u64,
    limits: WorkspaceManifestLimits,
) -> Result<VerifiedWorkspaceManifest> {
    let row:Option<(i64,i64,String,Vec<u8>,i64,i64,i64)>=sqlx::query_as("SELECT w.epoch,w.seq,w.manifest_ref,w.manifest_hash,b.file_count,b.total_bytes,w.created_ms FROM workspace_revision w JOIN workspace_manifest_binding b USING(owner_id,workspace_id,revision_id) WHERE w.owner_id=? AND w.workspace_id=? AND w.revision_id=? AND b.project_id=? AND b.root_id=? AND b.root_revision=?")
        .bind(owner).bind(w.as_str()).bind(revision).bind(p.as_str()).bind(&root.root_id).bind(int(root.revision)?).fetch_optional(&mut **tx).await?;
    let (epoch, seq, mref, mhash, count, total, born) = row.ok_or(StoreError::SyncTransition)?;
    if born > int(now)?
        || count < 0
        || count > i64::from(limits.max_files)
        || total < 0
        || uint(total)? > limits.max_total_bytes
    {
        return Err(StoreError::SyncTransition);
    }
    let rows:Vec<(i64,String,String,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT ordinal,logical_path,file_ref,file_hash,bytes,executable FROM workspace_manifest_file WHERE owner_id=? AND workspace_id=? AND revision_id=? ORDER BY ordinal LIMIT 4097")
        .bind(owner).bind(w.as_str()).bind(revision).fetch_all(&mut **tx).await?;
    if rows.len() as i64 != count {
        return Err(StoreError::Integrity);
    }
    let mut files = Vec::with_capacity(rows.len());
    for (ordinal, path, object_id, hash, bytes, mode) in rows {
        if ordinal != files.len() as i64 + 1 || !matches!(mode, 0 | 1) {
            return Err(StoreError::Integrity);
        }
        files.push(WorkspaceFile {
            path,
            object_id,
            sha256: decode_hash(hash)?,
            bytes: uint(bytes)?,
            executable: mode == 1,
        });
    }
    if validate_files(&files, limits)? != uint(total)? {
        return Err(StoreError::Integrity);
    }
    refs_on(tx, owner, w, &files, uint(born)?).await?;
    let hash = decode_hash(mhash)?;
    Ok(VerifiedWorkspaceManifest {
        snapshot: WorkspaceSnapshot {
            workspace_id: w.as_str().into(),
            head: WorkspaceHead {
                id: revision.into(),
                epoch: uint(epoch)?,
                sequence: uint(seq)?,
            },
            manifest_hash: hash,
        },
        project: p.clone(),
        root: root.clone(),
        manifest: ScheduleArtifact { id: mref, hash },
        total_bytes: uint(total)?,
        files,
    })
}
impl Instance {
    async fn verify_workspace_files(
        &self,
        uid: u32,
        w: &WorkspaceId,
        files: &[WorkspaceFile],
        limits: WorkspaceManifestLimits,
    ) -> Result<()> {
        validate_files(files, limits)?;
        let scope = PreferenceScope::Workspace(w.clone());
        let mut seen = BTreeSet::new();
        for f in files {
            if seen.insert((f.object_id.clone(), f.sha256, f.bytes)) {
                let b = self
                    .verify_cas_blob(
                        uid,
                        &scope,
                        &CasObject {
                            namespace: CasNamespace::Artifact,
                            id: f.object_id.clone(),
                        },
                        f.sha256,
                        limits.max_file_bytes,
                    )
                    .await?;
                if b.bytes != f.bytes {
                    return Err(StoreError::SyncTransition);
                }
            }
        }
        Ok(())
    }
    /// Publish only explicit stable input references. The caller must capture
    /// coherent source bytes; no claim of atomic snapshot of a live directory.
    /// Manifest, revision, retained file references and seal commit together.
    pub async fn publish_workspace_manifest(
        &mut self,
        uid: u32,
        p: &ProjectId,
        w: &WorkspaceId,
        root: &WorkspaceRootFence,
        expected: Option<&WorkspaceHead>,
        new_id: &str,
        new_epoch: bool,
        manifest_id: &str,
        files: &[WorkspaceFile],
        now: u64,
        limits: WorkspaceManifestLimits,
        cas_limits: CasPhysicalLimits,
    ) -> Result<VerifiedWorkspaceManifest> {
        if !valid_id(new_id) || !valid_id(manifest_id) {
            return Err(StoreError::SyncTransition);
        }
        let total = validate_files(files, limits)?;
        let mut tx = self.pool.begin().await?;
        let first_owner = root_on(&mut tx, uid, p, w, root, now).await?;
        if head_on(&mut tx, &first_owner, w).await?.as_ref() != expected {
            return Err(StoreError::SyncTransition);
        }
        refs_on(&mut tx, &first_owner, w, files, now).await?;
        tx.commit().await?;
        self.verify_workspace_files(uid, w, files, limits).await?;
        let (epoch, sequence, parent) = match expected {
            None if !new_epoch => (1, 1, None),
            None => return Err(StoreError::SyncTransition),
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
        let head = WorkspaceHead {
            id: new_id.into(),
            epoch,
            sequence,
        };
        let payload = encode(p, w, &head, root, files)?;
        let hash: [u8; 32] = Sha256::digest(&payload).into();
        let scope = PreferenceScope::Workspace(w.clone());
        let mut tx = self.pool.begin().await?;
        let owner = root_on(&mut tx, uid, p, w, root, now).await?;
        if owner != first_owner || head_on(&mut tx, &owner, w).await?.as_ref() != expected {
            return Err(StoreError::SyncTransition);
        }
        refs_on(&mut tx, &owner, w, files, now).await?;
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &CasObject {
                namespace: CasNamespace::Revision,
                id: manifest_id.into(),
            },
            VerifiedBlob {
                hash,
                bytes: payload.len() as u64,
            },
            now,
            false,
            cas_limits,
            payload.as_slice(),
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,parent_id,created_ms,manifest_ref,manifest_hash) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(w.as_str()).bind(new_id).bind(int(epoch)?).bind(int(sequence)?).bind(parent).bind(int(now)?).bind(manifest_id).bind(hash.as_slice()).execute(&mut *tx).await?;
        for (i, f) in files.iter().enumerate() {
            sqlx::query("INSERT INTO workspace_manifest_file(owner_id,workspace_id,revision_id,ordinal,logical_path,folded_path,file_ref,file_hash,bytes,executable) VALUES(?,?,?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(w.as_str()).bind(new_id).bind(int(i as u64+1)?).bind(&f.path).bind(f.path.to_ascii_lowercase()).bind(&f.object_id).bind(f.sha256.as_slice()).bind(int(f.bytes)?).bind(i64::from(f.executable)).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO workspace_manifest_binding VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(w.as_str())
            .bind(new_id)
            .bind(p.as_str())
            .bind(&root.root_id)
            .bind(int(root.revision)?)
            .bind(int(files.len() as u64)?)
            .bind(int(total)?)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(VerifiedWorkspaceManifest {
            snapshot: WorkspaceSnapshot {
                workspace_id: w.as_str().into(),
                head,
                manifest_hash: hash,
            },
            project: p.clone(),
            root: root.clone(),
            manifest: ScheduleArtifact {
                id: manifest_id.into(),
                hash,
            },
            total_bytes: total,
            files: files.to_vec(),
        })
    }
    /// Lists saved file references for an exact managed revision under the current
    /// root fence. No physical reads, path conversion or permission to open a file.
    pub async fn list_workspace_file_references(
        &self,
        uid: u32,
        query: &WorkspaceFileReferenceQuery<'_>,
    ) -> Result<WorkspaceFileReferencePage> {
        let w = query.workspace;
        let snap = query.snapshot;
        let root = query.root;
        if !(1..=16).contains(&query.limit)
            || query.after_ordinal > MAX_FILES as u32
            || snap.workspace_id != w.as_str()
            || !valid_id(&snap.head.id)
            || !valid_hash(&snap.manifest_hash)
        {
            return Err(StoreError::SyncTransition);
        }

        let mut tx = self.pool.begin().await?;
        let owner = root_on(&mut tx, uid, query.project, w, root, query.now_ms).await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT b.file_count FROM workspace_manifest_binding b
             JOIN workspace_revision r USING(owner_id,workspace_id,revision_id)
             WHERE b.owner_id=?1 AND b.workspace_id=?2 AND b.revision_id=?3
             AND b.project_id=?4 AND b.root_id=?5 AND b.root_revision=?6
             AND r.epoch=?7 AND r.seq=?8 AND r.manifest_hash=?9 AND r.created_ms<=?10",
        )
        .bind(&owner)
        .bind(w.as_str())
        .bind(&snap.head.id)
        .bind(query.project.as_str())
        .bind(&root.root_id)
        .bind(int(root.revision)?)
        .bind(int(snap.head.epoch)?)
        .bind(int(snap.head.sequence)?)
        .bind(snap.manifest_hash.as_slice())
        .bind(int(query.now_ms)?)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StoreError::SyncTransition)?;
        let after = i64::from(query.after_ordinal);
        if !(0..=MAX_FILES as i64).contains(&count) || after > count {
            return Err(StoreError::SyncTransition);
        }
        let expected = (count - after).min(i64::from(query.limit));
        type FileRow = (i64, String, String, Vec<u8>, i64, i64);
        let rows: Vec<FileRow> =
            sqlx::query_as(include_str!("../queries/workspace_file_reference_page.sql"))
                .bind(owner)
                .bind(w.as_str())
                .bind(&snap.head.id)
                .bind(after)
                .bind(expected)
                .fetch_all(&mut *tx)
                .await?;
        if rows.len() as i64 != expected {
            return Err(StoreError::Integrity);
        }
        let mut files = Vec::with_capacity(rows.len());
        for (ordinal, path, object_id, hash, bytes, mode) in rows {
            if ordinal != after + files.len() as i64 + 1
                || !path_ok(&path)
                || !valid_id(&object_id)
                || !matches!(mode, 0 | 1)
            {
                return Err(StoreError::Integrity);
            }
            files.push(WorkspaceFile {
                path,
                object_id,
                sha256: decode_hash(hash)?,
                bytes: uint(bytes)?,
                executable: mode == 1,
            });
        }
        let last = after + expected;
        let next = if last < count {
            Some(u32::try_from(last).map_err(|_| StoreError::IntegerRange)?)
        } else {
            None
        };
        tx.commit().await?;
        Ok(WorkspaceFileReferencePage { files, next })
    }

    /// Exact historical revision is permitted only with a still-current root
    /// fence. Metadata-only legacy revisions and damaged CAS fail closed.
    pub async fn read_workspace_manifest(
        &self,
        uid: u32,
        p: &ProjectId,
        w: &WorkspaceId,
        revision: &str,
        root: &WorkspaceRootFence,
        now: u64,
        limits: WorkspaceManifestLimits,
    ) -> Result<VerifiedWorkspaceManifest> {
        if !valid_id(revision) {
            return Err(StoreError::SyncTransition);
        }
        let mut tx = self.pool.begin().await?;
        let first_owner = root_on(&mut tx, uid, p, w, root, now).await?;
        let m = load_on(&mut tx, &first_owner, p, w, revision, root, now, limits).await?;
        tx.commit().await?;
        let bytes = self
            .read_cas_bytes(
                uid,
                &PreferenceScope::Workspace(w.clone()),
                &CasObject {
                    namespace: CasNamespace::Revision,
                    id: m.manifest.id.clone(),
                },
                m.manifest.hash,
                MAX_MANIFEST,
            )
            .await?;
        if bytes != encode(p, w, &m.snapshot.head, root, &m.files)? {
            return Err(StoreError::SyncTransition);
        }
        self.verify_workspace_files(uid, w, &m.files, limits)
            .await?;
        let mut tx = self.pool.begin().await?;
        let current = root_on(&mut tx, uid, p, w, root, now).await?;
        if current != first_owner
            || load_on(&mut tx, &current, p, w, revision, root, now, limits).await? != m
        {
            return Err(StoreError::SyncTransition);
        }
        tx.commit().await?;
        Ok(m)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum WorkspaceChangeKind {
    Added,
    Modified,
    Deleted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceChange {
    pub path: String,
    pub kind: WorkspaceChangeKind,
    pub before: Option<WorkspaceFile>,
    pub after: Option<WorkspaceFile>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDeltaPlan {
    pub base: WorkspaceSnapshot,
    pub target: WorkspaceSnapshot,
    pub changes: Vec<WorkspaceChange>,
    /// Blobs not represented by the base content, not measured worker misses.
    pub candidate_blobs: Vec<WorkspaceFile>,
    pub candidate_bytes: u64,
}
fn same(a: Option<&WorkspaceFile>, b: Option<&WorkspaceFile>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.sha256 == b.sha256 && a.bytes == b.bytes && a.executable == b.executable
        }
        _ => false,
    }
}
fn file_map(files: &[WorkspaceFile]) -> BTreeMap<&str, &WorkspaceFile> {
    files.iter().map(|f| (f.path.as_str(), f)).collect()
}
fn diff(base: &[WorkspaceFile], target: &[WorkspaceFile]) -> Vec<WorkspaceChange> {
    let a = file_map(base);
    let b = file_map(target);
    let paths: BTreeSet<_> = a.keys().chain(b.keys()).copied().collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let old = a.get(path).copied();
            let new = b.get(path).copied();
            if same(old, new) {
                return None;
            }
            Some(WorkspaceChange {
                path: path.into(),
                kind: match (old, new) {
                    (None, Some(_)) => WorkspaceChangeKind::Added,
                    (Some(_), None) => WorkspaceChangeKind::Deleted,
                    _ => WorkspaceChangeKind::Modified,
                },
                before: old.cloned(),
                after: new.cloned(),
            })
        })
        .collect()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayDisposition {
    Unchanged,
    LocalOnly,
    RemoteOnly,
    Converged,
    Conflict,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayFileReview {
    pub path: String,
    pub disposition: OverlayDisposition,
    pub base: Option<WorkspaceFile>,
    pub local: Option<WorkspaceFile>,
    pub proposed: Option<WorkspaceFile>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceOverlayReview {
    pub base: WorkspaceSnapshot,
    pub current: WorkspaceSnapshot,
    pub entries: Vec<OverlayFileReview>,
    pub merged: Option<Vec<WorkspaceFile>>,
}
impl Instance {
    /// Content delta between exact verified revisions of one root and epoch.
    /// Renames are deliberately add/delete, no speculative rename matching.
    pub async fn plan_workspace_delta(
        &self,
        uid: u32,
        p: &ProjectId,
        w: &WorkspaceId,
        root: &WorkspaceRootFence,
        base: &str,
        target: &str,
        now: u64,
        limits: WorkspaceManifestLimits,
    ) -> Result<WorkspaceDeltaPlan> {
        let a = self
            .read_workspace_manifest(uid, p, w, base, root, now, limits)
            .await?;
        let b = self
            .read_workspace_manifest(uid, p, w, target, root, now, limits)
            .await?;
        if a.snapshot.head.epoch != b.snapshot.head.epoch
            || a.snapshot.head.sequence >= b.snapshot.head.sequence
        {
            return Err(StoreError::SyncTransition);
        }
        let old: BTreeSet<_> = a.files.iter().map(|f| f.sha256).collect();
        let mut seen = BTreeSet::new();
        let mut candidate_blobs = Vec::new();
        let mut candidate_bytes = 0u64;
        for f in &b.files {
            if !old.contains(&f.sha256) && seen.insert(f.sha256) {
                candidate_bytes = candidate_bytes
                    .checked_add(f.bytes)
                    .ok_or(StoreError::IntegerRange)?;
                candidate_blobs.push(f.clone());
            }
        }
        let changes = diff(&a.files, &b.files);
        Ok(WorkspaceDeltaPlan {
            base: a.snapshot,
            target: b.snapshot,
            changes,
            candidate_blobs,
            candidate_bytes,
        })
    }
    /// File-level three-way review of explicitly staged proposed CAS refs.
    /// No text merge, path writes, authorization or automatic publication.
    pub async fn review_workspace_overlay(
        &self,
        uid: u32,
        p: &ProjectId,
        w: &WorkspaceId,
        root: &WorkspaceRootFence,
        base: &str,
        expected_current: &WorkspaceHead,
        proposed: &[WorkspaceFile],
        now: u64,
        limits: WorkspaceManifestLimits,
    ) -> Result<WorkspaceOverlayReview> {
        let a = self
            .read_workspace_manifest(uid, p, w, base, root, now, limits)
            .await?;
        let b = self
            .read_workspace_manifest(uid, p, w, &expected_current.id, root, now, limits)
            .await?;
        if &b.snapshot.head != expected_current
            || a.snapshot.head.epoch != b.snapshot.head.epoch
            || a.snapshot.head.sequence > b.snapshot.head.sequence
        {
            return Err(StoreError::SyncTransition);
        }
        self.verify_workspace_files(uid, w, proposed, limits)
            .await?;
        let mut tx = self.pool.begin().await?;
        let owner = root_on(&mut tx, uid, p, w, root, now).await?;
        if head_on(&mut tx, &owner, w).await?.as_ref() != Some(expected_current) {
            return Err(StoreError::SyncTransition);
        }
        refs_on(&mut tx, &owner, w, proposed, now).await?;
        tx.commit().await?;
        let base_map = file_map(&a.files);
        let local = file_map(&b.files);
        let remote = file_map(proposed);
        let paths: BTreeSet<_> = base_map
            .keys()
            .chain(local.keys())
            .chain(remote.keys())
            .copied()
            .collect();
        let mut entries = Vec::new();
        let mut merged = Vec::new();
        let mut conflict = false;
        for path in paths {
            let original = base_map.get(path).copied();
            let l = local.get(path).copied();
            let r = remote.get(path).copied();
            let local_changed = !same(original, l);
            let remote_changed = !same(original, r);
            let (disposition, chosen) = match (local_changed, remote_changed) {
                (false, false) => (OverlayDisposition::Unchanged, l),
                (true, false) => (OverlayDisposition::LocalOnly, l),
                (false, true) => (OverlayDisposition::RemoteOnly, r),
                (true, true) if same(l, r) => (OverlayDisposition::Converged, l),
                (true, true) => {
                    conflict = true;
                    (OverlayDisposition::Conflict, None)
                }
            };
            if let Some(f) = chosen {
                merged.push(f.clone());
            }
            entries.push(OverlayFileReview {
                path: path.into(),
                disposition,
                base: original.cloned(),
                local: l.cloned(),
                proposed: r.cloned(),
            });
        }
        // Cross-file collisions (case, directory/file, budget) also prohibit
        // a merged proposal even when individual file choices are independent.
        let merged = if conflict || validate_files(&merged, limits).is_err() {
            None
        } else {
            Some(merged)
        };
        Ok(WorkspaceOverlayReview {
            base: a.snapshot,
            current: b.snapshot,
            entries,
            merged,
        })
    }
}
