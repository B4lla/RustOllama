//! Recover exact F04 checkpoint identities after losing in-memory receipts.
use super::{ApplyError, Receipt, Result};
use crate::{
    Checkpoint, Workspace,
    sync::{Error, Path, Scope},
};
use std::fs;

const MAX_SCAN: usize = 4096;

/// Validate the original checkpoint before rollback. In particular, never
/// let a valid checkpoint for a different file mutate that file first.
pub(super) fn validate_checkpoint(
    workspace: &Workspace,
    id: &str,
    path: &str,
    before: &str,
    after: &str,
) -> Result<()> {
    if !crate::valid_hash(id) {
        return Err(crate::Error::InvalidCheckpoint.into());
    }
    let bytes = crate::read_bounded(
        &workspace.control.join(format!("{id}.json")),
        crate::MAX_CHECKPOINT,
    )?;
    if crate::digest(&bytes) != id {
        return Err(crate::Error::InvalidCheckpoint.into());
    }
    let cp: Checkpoint = serde_json::from_slice(&bytes).map_err(crate::Error::from)?;
    if cp.version != 1
        || cp.root != workspace.root
        || cp.path != path
        || cp.before != before
        || cp.after != after
        || !crate::valid_hash(before)
        || !crate::valid_hash(after)
        || before == after
        || cp.original.len() > crate::MAX_FILE
        || cp.original.as_bytes().contains(&0)
        || crate::digest(cp.original.as_bytes()) != before
    {
        return Err(crate::Error::InvalidCheckpoint.into());
    }
    Ok(())
}

/// Scan only bounded checkpoint names inside the already locked trusted
/// control directory. A corrupt recognized checkpoint fails closed;
/// unrelated valid checkpoints cannot be used to roll back this path.
pub(super) fn recover(
    workspace: &Workspace,
    scope: &Scope,
    path: &Path,
    before: &str,
    after: &str,
) -> Result<Receipt> {
    let mut matched = None;
    for (i, entry) in fs::read_dir(&workspace.control)
        .map_err(crate::Error::from)?
        .enumerate()
    {
        if i >= MAX_SCAN {
            return Err(Error::Limit.into());
        }
        let entry = entry.map_err(crate::Error::from)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(id) = name.strip_suffix(".json").filter(|s| crate::valid_hash(s)) else {
            continue;
        };
        let bytes = crate::read_bounded(&entry.path(), crate::MAX_CHECKPOINT)?;
        if crate::digest(&bytes) != id {
            return Err(crate::Error::InvalidCheckpoint.into());
        }
        let cp: Checkpoint = serde_json::from_slice(&bytes).map_err(crate::Error::from)?;
        if cp.root != workspace.root
            || cp.path != path.relative
            || cp.before != before
            || cp.after != after
        {
            continue;
        }
        validate_checkpoint(workspace, id, &path.relative, before, after)?;
        if matched.is_some() {
            return Err(Error::Conflict.into());
        }
        matched = Some(id.to_owned());
    }
    let checkpoint = matched.ok_or(ApplyError::Storage(crate::Error::InvalidCheckpoint))?;
    Ok(Receipt {
        scope: scope.clone(),
        path: path.clone(),
        before: before.to_owned(),
        after: after.to_owned(),
        checkpoint,
    })
}
