//! Durable isolated restore under the existing local binding lock.
//! Not a second catalog, CAS, authorization service or hostile-writer sandbox.
use super::*;
use crate::{
    CheckpointStore, RestoreReceipt, RestoreReview, StructureEntry,
    checkpoint::{
        destination, load, materialize_checkpoint, restore_receipt, restore_review_for,
        verify_materialized,
    },
    review_restore,
};

pub(super) const RESTORE_INTENT: &str = "checkpoint-restore-intent.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedRestoreReview {
    pub restore: RestoreReview,
    pub staging: PathBuf,
    pub registry_sha256: String,
    pub approval: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    review: ManagedRestoreReview,
    phase: Phase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreRecoveryState {
    NoArtifacts,
    PartialStage,
    ReadyToPublish,
    Published,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreRecoveryReview {
    pub original: ManagedRestoreReview,
    pub state: RestoreRecoveryState,
    pub registry_sha256: String,
    pub approval: String,
}

/// Host must establish that previous workers are stopped, exact owner/project
/// scope is authorized, and the parent/stage/destination are private and
/// exclusively leased. No grant is implied by a digest or local lock.
pub trait RestoreRecoveryAuthority {
    fn verify_quiescent(&mut self, review: &RestoreRecoveryReview) -> Result<()>;
}

fn staging_path(review: &RestoreReview) -> Result<PathBuf> {
    if !valid_hash(&review.approval) {
        return Err(Error::InvalidCheckpoint);
    }
    let parent = review.destination.parent().ok_or(Error::UnsafePath)?;
    Ok(parent.join(format!(".workspace-restore-{}", review.approval)))
}

fn approval(review: &ManagedRestoreReview) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-managed-restore-v1",
        &review.restore,
        &review.staging,
        &review.registry_sha256,
    ))?))
}

fn create_stage(path: &Path) -> Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)?;
    if private_dir(path)? != path {
        return Err(Error::UnsafePath);
    }
    // Windows directory ACLs and exclusive parent lease are host requirements.
    sync_directory(path.parent().ok_or(Error::UnsafePath)?)
}

impl FolderBindings {
    fn restore_paths(&self, review: &ManagedRestoreReview) -> Result<()> {
        let target = &review.restore.destination;
        let parent = private_dir(target.parent().ok_or(Error::UnsafePath)?)?;
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::UnsafePath)?;
        crate::segments(name)?;
        if parent.join(name) != *target
            || staging_path(&review.restore)? != review.staging
            || overlaps(target, &review.staging)
        {
            return Err(Error::UnsafePath);
        }
        for path in [target, &review.staging] {
            if overlaps(path, &self.directory) {
                return Err(Error::Conflict);
            }
            for b in self.registry.bindings.values() {
                if overlaps(path, &b.root) || overlaps(path, &b.control) {
                    return Err(Error::Conflict);
                }
                if let Some(admin) = &b.worktree_admin {
                    if overlaps(path, worktree_common(admin)?) {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        Ok(())
    }

    /// Review without writing. Both destination and deterministic staging
    /// path must be absent and outside every locally registered root/control.
    /// The host additionally protects CAS roots and unregistered live roots.
    pub fn review_managed_restore(
        &self,
        store: &mut impl CheckpointStore,
        checkpoint: &str,
        path: &Path,
    ) -> Result<ManagedRestoreReview> {
        absent(&self.directory.join(INTENT_FILE))?;
        absent(&self.directory.join(remote::CLONE_INTENT))?;
        absent(&self.directory.join(RESTORE_INTENT))?;
        let restore = review_restore(store, checkpoint, path)?;
        let staging = staging_path(&restore)?;
        let mut review = ManagedRestoreReview {
            restore,
            staging,
            registry_sha256: self.registry_sha256()?,
            approval: String::new(),
        };
        self.restore_paths(&review)?;
        absent(&review.staging)?;
        review.approval = approval(&review)?;
        Ok(review)
    }

    /// Normal binding creation must not claim an outstanding stage or
    /// destination. Unrelated bindings can still be registered.
    pub(super) fn protect_pending_restore(&self, root: &Path, control: &Path) -> Result<()> {
        let path = self.directory.join(RESTORE_INTENT);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        let intent = self.read_restore_intent()?;
        for candidate in [root, control] {
            if overlaps(candidate, &intent.review.staging)
                || overlaps(candidate, &intent.review.restore.destination)
            {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }

    fn read_restore_intent(&self) -> Result<Intent> {
        let bytes = read_bounded(&self.directory.join(RESTORE_INTENT), MAX_INTENT)?;
        let intent: Intent = serde_json::from_slice(&bytes)?;
        if intent.version != 1
            || !valid_hash(&intent.review.registry_sha256)
            || approval(&intent.review)? != intent.review.approval
        {
            return Err(Error::InvalidCheckpoint);
        }
        self.restore_paths(&intent.review)?;
        Ok(intent)
    }

    fn write_restore_intent(&self, intent: &Intent, prior: Option<&Intent>) -> Result<()> {
        let bytes = serde_json::to_vec(intent)?;
        if bytes.len() > MAX_INTENT {
            return Err(Error::Limit);
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.directory)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let path = self.directory.join(RESTORE_INTENT);
        if let Some(prior) = prior {
            if self.read_restore_intent()? != *prior {
                return Err(Error::Conflict);
            }
            temp.persist(path).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(path).map_err(|e| e.error)?;
        }
        sync_directory(&self.directory)
    }

    fn clear_restore_intent(&self, intent: &Intent) -> Result<()> {
        if self.read_restore_intent()? != *intent {
            return Err(Error::Conflict);
        }
        fs::remove_file(self.directory.join(RESTORE_INTENT))?;
        sync_directory(&self.directory)
    }

    /// Durable intent before materialization, durable Ready after audit/sync,
    /// then rename and sync parent. Never delete or replay on uncertain failure.
    /// Caller owns host authorization, scope and exclusive private parent.
    pub fn restore_managed(
        &mut self,
        store: &mut impl CheckpointStore,
        review: &ManagedRestoreReview,
        confirmed: bool,
    ) -> Result<RestoreReceipt> {
        if !confirmed
            || self.review_managed_restore(
                store,
                &review.restore.checkpoint,
                &review.restore.destination,
            )? != *review
        {
            return Err(Error::Conflict);
        }
        let manifest = load(store, &review.restore.checkpoint)?;
        let prepared = Intent {
            version: 1,
            review: review.clone(),
            phase: Phase::Prepared,
        };
        self.write_restore_intent(&prepared, None)?;
        create_stage(&review.staging)?;
        let total = materialize_checkpoint(store, &manifest, &review.staging)?;
        let ready = Intent {
            phase: Phase::Ready,
            ..prepared.clone()
        };
        self.write_restore_intent(&ready, Some(&prepared))?;
        destination(&review.restore.destination)?;
        fs::rename(&review.staging, &review.restore.destination)?;
        sync_directory(
            review
                .restore
                .destination
                .parent()
                .ok_or(Error::UnsafePath)?,
        )?;
        self.clear_restore_intent(&ready)?;
        Ok(restore_receipt(&review.restore, total))
    }

    /// Review exact recorded paths only. No listing unrelated staging folders.
    /// A complete-looking Prepared stage is still partial: durable Ready was
    /// never observed. Invalid Ready or published content fails closed.
    pub fn review_managed_restore_recovery(
        &self,
        store: &mut impl CheckpointStore,
    ) -> Result<RestoreRecoveryReview> {
        let intent = self.read_restore_intent()?;
        let r = &intent.review;
        let manifest = load(store, &r.restore.checkpoint)?;
        if restore_review_for(&manifest, &r.restore.checkpoint, &r.restore.destination)?
            != r.restore
        {
            return Err(Error::InvalidCheckpoint);
        }
        let stage = directory_present(&r.staging)?;
        let target = directory_present(&r.restore.destination)?;
        let state = match (intent.phase, stage, target) {
            (Phase::Prepared, false, false) => RestoreRecoveryState::NoArtifacts,
            (Phase::Prepared, true, false) => RestoreRecoveryState::PartialStage,
            (Phase::Ready, true, false) => {
                verify_materialized(&r.staging, &manifest)?;
                RestoreRecoveryState::ReadyToPublish
            }
            (Phase::Ready, false, true) => {
                verify_materialized(&r.restore.destination, &manifest)?;
                RestoreRecoveryState::Published
            }
            _ => return Err(Error::Conflict),
        };
        let registry_sha256 = self.registry_sha256()?;
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-managed-restore-recovery-v1",
            &intent,
            state,
            &registry_sha256,
        ))?);
        Ok(RestoreRecoveryReview {
            original: intent.review,
            state,
            registry_sha256,
            approval,
        })
    }

    /// Explicit recovery never reads object payloads or deletes a stage.
    /// Ready means the original materializer reported sync/audit success;
    /// Windows parent-directory durability is not established by std.
    pub fn recover_managed_restore(
        &mut self,
        store: &mut impl CheckpointStore,
        review: &RestoreRecoveryReview,
        confirmed: bool,
        authority: &mut impl RestoreRecoveryAuthority,
    ) -> Result<Option<RestoreReceipt>> {
        if !confirmed
            || review.state == RestoreRecoveryState::PartialStage
            || self.review_managed_restore_recovery(store)? != *review
        {
            return Err(Error::Conflict);
        }
        authority.verify_quiescent(review)?;
        if self.review_managed_restore_recovery(store)? != *review {
            return Err(Error::Conflict);
        }
        let intent = self.read_restore_intent()?;
        let r = &intent.review;
        let result = match review.state {
            RestoreRecoveryState::NoArtifacts => None,
            RestoreRecoveryState::ReadyToPublish | RestoreRecoveryState::Published => {
                let manifest = load(store, &r.restore.checkpoint)?;
                let total = manifest
                    .source
                    .entries
                    .values()
                    .try_fold(0u64, |total, entry| {
                        let bytes = match entry {
                            StructureEntry::File { bytes, .. } => *bytes,
                            _ => 0,
                        };
                        total.checked_add(bytes).ok_or(Error::Limit)
                    })?;
                if review.state == RestoreRecoveryState::ReadyToPublish {
                    verify_materialized(&r.staging, &manifest)?;
                    destination(&r.restore.destination)?;
                    fs::rename(&r.staging, &r.restore.destination)?;
                }
                verify_materialized(&r.restore.destination, &manifest)?;
                sync_directory(r.restore.destination.parent().ok_or(Error::UnsafePath)?)?;
                Some(restore_receipt(&r.restore, total))
            }
            RestoreRecoveryState::PartialStage => return Err(Error::Conflict),
        };
        self.clear_restore_intent(&intent)?;
        Ok(result)
    }
}
