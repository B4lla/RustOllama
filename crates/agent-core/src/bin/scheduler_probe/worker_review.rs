//! Read-only worker journal/checkpoint correlation; no restore or reconcile.
use super::{
    File, Path, Read, Result, Root, Scope, digest, directory, error, output, private_file,
    sealed_result::{self, KeySpec},
};
use crate::scheduler::{
    control::Fence,
    durable::{
        sqlite::SqliteCheckpointStore,
        worker_protocol::{RecoveryAction, WorkerJournal},
    },
};
use sha2::{Digest, Sha256};
use sqlx::Connection;
pub(super) async fn review(
    root: &Root,
    scope: &Scope,
    journal: &Path,
    host: &KeySpec,
    worker: &KeySpec,
    fence: &Path,
    expected: Option<&str>,
) -> Result<()> {
    review_inner(
        root, scope, journal, host, worker, fence, expected, false, None, false,
    )
    .await
}
pub(super) async fn repair(
    root: &Root,
    scope: &Scope,
    journal: &Path,
    host: &KeySpec,
    worker: &KeySpec,
    fence: &Path,
    expected: &str,
) -> Result<()> {
    review_inner(
        root,
        scope,
        journal,
        host,
        worker,
        fence,
        Some(expected),
        true,
        None,
        false,
    )
    .await
}
pub(super) async fn recover(
    root: &Root,
    scope: &Scope,
    journal: &Path,
    host: &KeySpec,
    worker: &KeySpec,
    fence: &Path,
    action: &str,
    evidence: Option<&str>,
    expected: Option<&str>,
) -> Result<()> {
    let action = match action {
        "quarantine" => RecoveryAction::Quarantine,
        "fail" => RecoveryAction::Fail,
        "cancel" => RecoveryAction::Cancel,
        _ => return Err("invalid controlled recovery action".into()),
    };
    if let Some(h) = evidence {
        digest(h)?;
    }
    review_inner(
        root,
        scope,
        journal,
        host,
        worker,
        fence,
        expected,
        false,
        Some((action, evidence)),
        false,
    )
    .await
}
pub(super) fn attempts(root: &Root, scope: &Scope, path: &Path, host: &KeySpec) -> Result<()> {
    let path = directory(path)?;
    if path.starts_with(&root.path) || root.path.starts_with(&path) {
        return Err("worker journal overlaps scheduler".into());
    }
    let key = sealed_result::key(host, &[root.path.as_path(), path.as_path()])?;
    let journal = WorkerJournal::open(&path, scope, key, false).map_err(error)?;
    output(&journal.attempts(scope).map_err(error)?)
}
pub(super) async fn result_read(
    root: &Root,
    scope: &Scope,
    journal: &Path,
    host: &KeySpec,
    worker: &KeySpec,
    fence: &Path,
    expected: &str,
) -> Result<()> {
    review_inner(
        root,
        scope,
        journal,
        host,
        worker,
        fence,
        Some(expected),
        false,
        None,
        true,
    )
    .await
}
async fn review_inner(
    root: &Root,
    scope: &Scope,
    journal: &Path,
    host: &KeySpec,
    worker: &KeySpec,
    fence: &Path,
    expected: Option<&str>,
    repair: bool,
    recovery: Option<(RecoveryAction, Option<&str>)>,
    read_result: bool,
) -> Result<()> {
    if let Some(h) = expected {
        digest(h)?;
    }
    let journal = directory(journal)?;
    if journal.starts_with(&root.path) || root.path.starts_with(&journal) {
        return Err("worker journal overlaps scheduler".into());
    }
    let parent = directory(
        fence
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    if parent.starts_with(&journal) || parent.starts_with(&root.path) {
        return Err("fence manifest overlaps protected roots".into());
    }
    let meta = private_file(fence)?;
    if meta.len() == 0 || meta.len() > 16384 {
        return Err("fence manifest size".into());
    }
    let mut raw = Vec::new();
    File::open(fence)?.take(16385).read_to_end(&mut raw)?;
    if raw.len() as u64 != meta.len() {
        return Err("fence manifest changed".into());
    }
    let fence: Fence = serde_json::from_slice(&raw)?;
    let roots = [root.path.as_path(), journal.as_path()];
    let host_key = sealed_result::key(host, &roots)?;
    let worker_key = sealed_result::key(worker, &roots)?;
    let journal = WorkerJournal::open(&journal, scope, host_key, false).map_err(error)?;
    let mut conn = root
        .connect(false, !(recovery.is_some() && expected.is_some()))
        .await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    if read_result {
        // Only local-controlled results have a host-side deletion guard
        // in this lab; provider/remote retrieval requires product policy.
        if fence.lease.worker != "local-controlled" {
            return Err("local controlled result required".into());
        }
        let id = journal
            .local_fence_id(store, scope, &fence, &worker_key)
            .await
            .map_err(error)?;
        super::local_recovery::guard_result(&root.path, &id)?;
        let store = SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?;
        let payload = journal
            .read_completed(
                store,
                scope,
                &fence,
                &worker_key,
                expected.ok_or("review digest required")?,
            )
            .await
            .map_err(error)?;
        conn.close().await?;
        // Deliberate plaintext output; never in status/history or logs.
        use std::io::Write;
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        out.write_all(&payload)?;
        out.write_all(b"\n")?;
        out.flush()?;
        return Ok(());
    }
    let report = if let Some((action, evidence)) = recovery {
        // Compute the exact local fence ID from the authenticated journal
        // binding and the current checkpoint, not a user-selected path.
        let id = journal
            .local_fence_id(store, scope, &fence, &worker_key)
            .await
            .map_err(error)?;
        let observation = super::fence_evidence::observe(&root.path, &id)?;
        if action != RecoveryAction::Quarantine
            && observation == super::fence_evidence::Observation::Live
        {
            return Err("live cgroup prevents resolution".into());
        }
        let observation_sha = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "rustollama-local-recovery-observation-v1",
                &id,
                observation
            ))?)
        );
        let store = SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?;
        let r = journal
            .recover(
                store,
                scope,
                &fence,
                &worker_key,
                action,
                &observation_sha,
                evidence,
                expected,
            )
            .await
            .map_err(error)?;
        serde_json::json!({"review":r,"fence_observation":observation,"independent_operator_release_required":action!=RecoveryAction::Quarantine})
    } else if repair {
        journal
            .repair_completion(
                store,
                scope,
                &fence,
                &worker_key,
                expected.ok_or("review digest required")?,
            )
            .await
            .map_err(error)?
    } else {
        let report = journal
            .checkpoint_review(store, scope, &fence, &worker_key)
            .await
            .map_err(error)?;
        if expected.is_some_and(|h| report["review_sha256"].as_str() != Some(h)) {
            return Err("worker review digest changed".into());
        }
        report
    };
    conn.close().await?;
    output(&report)
}
