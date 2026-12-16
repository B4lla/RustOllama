//! Offline verified key rotation to a different root. Neither cutover nor
//! deletion of old keys/material is performed by these commands.
use super::sealed_result::{self, KeySpec};
use super::{
    File, Path, Read, Result, Root, Scope, digest, directory, error, message_registry, output,
    private_file, sealed_message_store,
};
use crate::scheduler::durable::{
    editor::EditorSession, messages::MessageStore, sqlite::SqliteCheckpointStore,
};
use serde::Deserialize;
use sqlx::Connection;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionRef {
    job: String,
    revision: [u8; 32],
}
fn refs(path: &Path) -> Result<Vec<RevisionRef>> {
    directory(
        path.parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(path)?;
    const MAX: u64 = 128 * 1024;
    if m.len() == 0 || m.len() > MAX {
        return Err("revision inventory size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX {
        return Err("revision inventory changed".into());
    }
    let list: Vec<RevisionRef> = serde_json::from_slice(&raw)?;
    if list.len() > 512 {
        return Err("revision inventory limit".into());
    }
    Ok(list)
}
async fn quiescent(root: &Root, scope: &Scope) -> Result<()> {
    let mut conn = root.connect(false, true).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let session = EditorSession::open(store, scope.clone())
        .await
        .map_err(error)?;
    drop(session);
    conn.close().await?;
    Ok(())
}
pub(super) async fn delete_message(
    root: &Root,
    scope: &Scope,
    source: &Path,
    key: &KeySpec,
    job: &str,
    revision: [u8; 32],
    expected: Option<&str>,
    status_only: bool,
) -> Result<()> {
    if let Some(h) = expected {
        digest(h)?;
    }
    let source = directory(source)?;
    if source.starts_with(&root.path) || root.path.starts_with(&source) {
        return Err("distinct message root required".into());
    }
    super::local_recovery::check_result_registry(&root.path, &source, scope)?;
    let messages = sealed_message_store(root, &source, scope, key, false)?;
    let mut conn = root.connect(false, true).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let q = EditorSession::open(store, scope.clone())
        .await
        .map_err(error)?;
    let review = q
        .delete_terminal_message(job, revision, &messages, expected, status_only)
        .map_err(error)?;
    drop(q);
    conn.close().await?;
    output(&review)
}
pub(super) async fn deleted_messages(
    root: &Root,
    scope: &Scope,
    source: &Path,
    key: &KeySpec,
) -> Result<()> {
    quiescent(root, scope).await?;
    let source = directory(source)?;
    if source.starts_with(&root.path) || root.path.starts_with(&source) {
        return Err("distinct message root required".into());
    }
    super::local_recovery::check_result_registry(&root.path, &source, scope)?;
    let messages = sealed_message_store(root, &source, scope, key, false)?;
    output(&messages.deleted_review(scope).map_err(error)?)
}
pub(super) async fn reconcile_messages(
    root: &Root,
    scope: &Scope,
    source: &Path,
    key: &KeySpec,
    expected: Option<&str>,
) -> Result<()> {
    if let Some(h) = expected {
        digest(h)?;
    }
    quiescent(root, scope).await?;
    let source = directory(source)?;
    if source.starts_with(&root.path) || root.path.starts_with(&source) {
        return Err("distinct message root required".into());
    }
    let registry =
        message_registry(root, &source)?.ok_or("configure message tombstone registry")?;
    let material = sealed_result::key(
        key,
        &[root.path.as_path(), source.as_path(), registry.as_path()],
    )?;
    output(
        &MessageStore::reconcile_registry(&source, scope, material, &registry, expected)
            .map_err(error)?,
    )
}
pub(super) async fn restore_messages(
    root: &Root,
    scope: &Scope,
    source: &Path,
    key: &KeySpec,
    candidate: &Path,
) -> Result<()> {
    quiescent(root, scope).await?;
    let candidate = directory(candidate)?;
    if candidate.starts_with(&root.path) || root.path.starts_with(&candidate) {
        return Err("candidate overlaps scheduler".into());
    }
    let store = sealed_message_store(root, source, scope, key, false)?;
    output(&store.restore_review(scope, &candidate).map_err(error)?)
}
pub(super) async fn review_messages(
    root: &Root,
    scope: &Scope,
    source: &Path,
    key: &KeySpec,
    manifest: &Path,
) -> Result<()> {
    quiescent(root, scope).await?;
    let source = directory(source)?;
    if source.starts_with(&root.path) || root.path.starts_with(&source) {
        return Err("distinct message root required".into());
    }
    let src = sealed_message_store(root, &source, scope, key, false)?;
    let mut conn = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let mut jobs = Vec::new();
    for r in refs(manifest)? {
        let j = store
            .revision(scope, &r.job, r.revision)
            .await
            .map_err(error)?
            .ok_or("revision missing from durable history")?;
        if j.id != r.job || j.revision != r.revision {
            return Err("revision mismatch".into());
        }
        jobs.push(j);
    }
    let review = src.retention_review(scope, &jobs).map_err(error)?;
    drop(store);
    conn.close().await?;
    output(&review)
}
pub(super) async fn messages(
    root: &Root,
    scope: &Scope,
    source: &Path,
    destination: &Path,
    old: &KeySpec,
    new: &KeySpec,
    manifest: &Path,
    expected: Option<&str>,
) -> Result<()> {
    if let Some(expected) = expected {
        digest(expected)?;
    }
    quiescent(root, scope).await?;
    let source = directory(source)?;
    let destination = directory(destination)?;
    let dirs = [root.path.as_path(), source.as_path(), destination.as_path()];
    for (i, a) in dirs.iter().enumerate() {
        for b in &dirs[i + 1..] {
            if a.starts_with(b) || b.starts_with(a) {
                return Err("distinct rotation roots required".into());
            }
        }
    }
    let registry = message_registry(root, &source)?;
    if message_registry(root, &destination)? != registry {
        return Err("registry configuration changed".into());
    }
    let mut key_roots = dirs.to_vec();
    if let Some(r) = &registry {
        key_roots.push(r.as_path());
    }
    sealed_result::validate_key_location(old, &key_roots)?;
    let new_key = sealed_result::key(new, &key_roots)?;
    let src = sealed_message_store(root, &source, scope, old, false)?;
    let mut conn = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let mut jobs = Vec::new();
    for r in refs(manifest)? {
        let j = store
            .revision(scope, &r.job, r.revision)
            .await
            .map_err(error)?
            .ok_or("revision missing from durable history")?;
        if j.id != r.job || j.revision != r.revision {
            return Err("revision mismatch".into());
        }
        jobs.push(j);
    }
    let review = src
        .rotate_copy(scope, &jobs, &destination, new_key, expected)
        .map_err(error)?;
    drop(store);
    conn.close().await?;
    output(
        &serde_json::json!({"review":review,"copied":expected.is_some(),"source_preserved":true,"cutover":false,"old_key_deleted":false}),
    )
}
pub(super) async fn results(
    root: &Root,
    scope: &Scope,
    source: &Path,
    destination: &Path,
    old: &KeySpec,
    new: &KeySpec,
    expected: Option<&str>,
) -> Result<()> {
    if let Some(expected) = expected {
        digest(expected)?;
    }
    quiescent(root, scope).await?;
    let source = directory(source)?;
    let destination = directory(destination)?;
    let dirs = [root.path.as_path(), source.as_path(), destination.as_path()];
    for (i, a) in dirs.iter().enumerate() {
        for b in &dirs[i + 1..] {
            if a.starts_with(b) || b.starts_with(a) {
                return Err("distinct rotation roots required".into());
            }
        }
    }
    let source = Root::lock(&source)?;
    let destination = Root::lock(&destination)?;
    let review =
        sealed_result::rotate_copy(root, &source, &destination, scope, old, new, expected)?;
    output(
        &serde_json::json!({"review":review,"copied":expected.is_some(),"source_preserved":true,"cutover":false,"old_key_deleted":false,"execution_proven":false}),
    )
}
