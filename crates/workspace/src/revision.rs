//! Optimistic revision-bound operations for the existing offline fixture.
//! The revision identifies observable eligible files, not a durable snapshot,
//! authorization grant, OS lock, or revision of excluded/unobserved data.
use super::{
    EditResult, Error, Manifest, ManifestDiff, Patch, PatchReview, Result, TreeSearch, Workspace,
    compare_manifests, digest, valid_hash,
};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevisionPatchReview {
    pub manifest_sha256: String,
    pub patch: PatchReview,
    pub approval_sha256: String,
}

impl Workspace {
    /// Refuse incomplete observations when establishing a strict revision.
    pub fn revision(&self) -> Result<Manifest> {
        let manifest = self.manifest()?;
        if manifest.unobserved != 0 {
            return Err(Error::Conflict);
        }
        Ok(manifest)
    }

    /// Check the current eligible-file observation against the expected
    /// digest, including additions, removals and content changes.
    pub fn require_revision(&self, expected: &str) -> Result<Manifest> {
        if !valid_hash(expected) {
            return Err(Error::Conflict);
        }
        let current = self.revision()?;
        if current.manifest_sha256 != expected {
            return Err(Error::Conflict);
        }
        Ok(current)
    }

    /// Read-only detection of drift from a previously observed manifest.
    /// No watcher, event journal or attribution of changes is implied.
    pub fn changes_since(&self, base: &Manifest) -> Result<ManifestDiff> {
        compare_manifests(base, &self.revision()?)
    }

    /// Reject stale observations both before and after search, including
    /// truncated results. An ABA change between observations is not detected.
    pub fn search_tree_at(&self, expected: &str, needle: &str, limit: usize) -> Result<TreeSearch> {
        self.require_revision(expected)?;
        let result = self.search_tree(needle, limit)?;
        if result.manifest_sha256 != expected || result.unobserved != 0 {
            return Err(Error::Conflict);
        }
        self.require_revision(expected)?;
        Ok(result)
    }

    /// Bind the existing exact file-level review to a global observation.
    /// The file must have been present in that observation, with that hash.
    pub fn review_patch_at(&self, expected: &str, patch: &Patch) -> Result<RevisionPatchReview> {
        let manifest = self.require_revision(expected)?;
        if !manifest.files.iter().any(|f| {
            f.path == patch.path
                && f.sha256 == patch.expected_sha256
                && f.kind == super::FileKind::Text
        }) {
            return Err(Error::Conflict);
        }
        let review = self.review_patch(patch)?;
        self.require_revision(expected)?;
        let approval_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-revision-review-v1",
            expected,
            &review.review_sha256,
        ))?);
        Ok(RevisionPatchReview {
            manifest_sha256: expected.to_owned(),
            patch: review,
            approval_sha256,
        })
    }

    /// Apply only an explicitly confirmed revision-bound review.
    /// No write on stale revision/approval. As in the original fixture,
    /// the final checks and OS rename are not atomic against external writers.
    pub fn apply_patch_at(
        &self,
        expected: &str,
        patch: &Patch,
        approval: &str,
        confirmed: bool,
    ) -> Result<EditResult> {
        if !confirmed || !valid_hash(approval) {
            return Err(Error::Conflict);
        }
        let review = self.review_patch_at(expected, patch)?;
        if review.approval_sha256 != approval {
            return Err(Error::Conflict);
        }
        self.require_revision(expected)?;
        self.apply_patch(patch, &review.patch.review_sha256, true)
    }
}
