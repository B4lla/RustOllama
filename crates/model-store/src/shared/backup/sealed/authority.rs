//! Multiple explicitly selected, locally locked deletion authorities.
//! The caller owns authorization, provenance and completeness. No network,
//! quorum, authenticated node protocol, auto-merge or physical deletion.
use super::delta::{EncryptedDelta, EncryptedDeltaReview};
use super::*;
const MAX_PEERS: usize = 8;
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PeerAuthorityReview {
    pub root_sha256: String,
    pub review: RestoreReview,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MultiAuthorityReview {
    pub primary_root_sha256: String,
    pub primary: EncryptedRestoreReview,
    pub peers: Vec<PeerAuthorityReview>,
    pub all_known_tombstones_preserved: bool,
    pub review_sha256: String,
    pub distributed_authority_authenticated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PeerDeltaAuthorityReview {
    pub root_sha256: String,
    pub review: RestoreReview,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MultiDeltaAuthorityReview {
    pub primary_root_sha256: String,
    pub primary: EncryptedDeltaReview,
    pub peers: Vec<PeerDeltaAuthorityReview>,
    pub all_known_tombstones_preserved: bool,
    pub review_sha256: String,
    pub distributed_authority_authenticated: bool,
}
fn root_hash(c: &SharedCas) -> String {
    digest(c.root.as_os_str().as_encoded_bytes())
}
fn check_roots(primary: &SharedCas, peers: &[&mut SharedCas], others: &[&Path]) -> Result<()> {
    if peers.is_empty() || peers.len() > MAX_PEERS {
        return Err(Error::Limit);
    }
    let mut paths = vec![primary.root.as_path()];
    for p in peers {
        paths.push(p.root.as_path());
    }
    paths.extend_from_slice(others);
    for (i, p) in paths.iter().enumerate() {
        for q in &paths[i + 1..] {
            separate(p, q)?;
        }
    }
    Ok(())
}
fn canonical(p: &Path) -> Result<PathBuf> {
    private_dir(p)?;
    Ok(p.canonicalize()?)
}
fn same_delta(a: &EncryptedDelta, b: &EncryptedDelta) -> Result<()> {
    if a != b {
        return Err(Error::Stale);
    }
    Ok(())
}
impl SharedCas {
    /// All peers are already locked cooperating roots. Compare each with
    /// the identical authenticated bundle; never infer missing authorities.
    /// Repeated full verification is deliberate; no cached approval token.
    pub async fn preview_multi_authority_restore(
        &mut self,
        peers: &mut [&mut SharedCas],
        bundle: &Path,
        scratch: &Path,
        key: &BackupKey,
        max: u64,
        confirmed_scratch: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<MultiAuthorityReview> {
        if !confirmed_scratch {
            return Err(Error::State);
        }
        let bundle = canonical(bundle)?;
        let scratch = canonical(scratch)?;
        check_roots(self, peers, &[&bundle, &scratch])?;
        let primary = self
            .preview_encrypted_restore_against(&bundle, &scratch, key, max, true, &mut progress)
            .await?;
        let mut reviews = Vec::new();
        for p in peers.iter_mut() {
            let other = p
                .preview_encrypted_restore_against(&bundle, &scratch, key, max, true, &mut progress)
                .await?;
            if other.backup != primary.backup {
                return Err(Error::Stale);
            }
            reviews.push(PeerAuthorityReview {
                root_sha256: root_hash(p),
                review: other.authority,
            });
        }
        reviews.sort_by(|a, b| a.root_sha256.cmp(&b.root_sha256));
        let all = primary.authority.known_tombstones_preserved
            && reviews.iter().all(|p| p.review.known_tombstones_preserved);
        let primary_root_sha256 = root_hash(self);
        let hash = digest(&serde_json::to_vec(&(
            "rust-ai-multi-authority-full-v1",
            &primary_root_sha256,
            &primary,
            &reviews,
            all,
        ))?);
        Ok(MultiAuthorityReview {
            primary_root_sha256,
            primary,
            peers: reviews,
            all_known_tombstones_preserved: all,
            review_sha256: hash,
            distributed_authority_authenticated: false,
        })
    }
    /// Keep every authority lock through re-review and final copy. The
    /// primary restore rechecks identical encrypted bundle and own review
    /// under its bundle lock before index publication.
    pub async fn restore_encrypted_multi_authority(
        &mut self,
        peers: &mut [&mut SharedCas],
        bundle: &Path,
        scratch: &Path,
        destination: &Path,
        key: &BackupKey,
        expected: &MultiAuthorityReview,
        max: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.all_known_tombstones_preserved {
            return Err(Error::State);
        }
        let bundle = canonical(bundle)?;
        let scratch = canonical(scratch)?;
        let dst = canonical(destination)?;
        check_roots(self, peers, &[&bundle, &scratch, &dst])?;
        let fresh = self
            .preview_multi_authority_restore(
                peers,
                &bundle,
                &scratch,
                key,
                max,
                true,
                &mut progress,
            )
            .await?;
        if &fresh != expected || !fresh.all_known_tombstones_preserved {
            return Err(Error::Stale);
        }
        self.restore_encrypted_against(
            &bundle,
            &dst,
            key,
            &fresh.primary,
            max,
            margin,
            true,
            progress,
        )
        .await
    }
    pub async fn preview_multi_delta_authority_restore(
        &mut self,
        peers: &mut [&mut SharedCas],
        base: &Path,
        delta: &Path,
        scratch: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        max: u64,
        confirmed_scratch: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<MultiDeltaAuthorityReview> {
        if !confirmed_scratch {
            return Err(Error::State);
        }
        let base = canonical(base)?;
        let delta = canonical(delta)?;
        let scratch = canonical(scratch)?;
        check_roots(self, peers, &[&base, &delta, &scratch])?;
        let primary = self
            .preview_encrypted_delta_restore(
                &base,
                &delta,
                &scratch,
                base_key,
                new_key,
                max,
                true,
                &mut progress,
            )
            .await?;
        let mut reviews = Vec::new();
        for p in peers.iter_mut() {
            let other = p
                .preview_encrypted_delta_restore(
                    &base,
                    &delta,
                    &scratch,
                    base_key,
                    new_key,
                    max,
                    true,
                    &mut progress,
                )
                .await?;
            same_delta(&primary.backup, &other.backup)?;
            reviews.push(PeerDeltaAuthorityReview {
                root_sha256: root_hash(p),
                review: other.authority,
            });
        }
        reviews.sort_by(|a, b| a.root_sha256.cmp(&b.root_sha256));
        let all = primary.authority.known_tombstones_preserved
            && reviews.iter().all(|p| p.review.known_tombstones_preserved);
        let primary_root_sha256 = root_hash(self);
        let hash = digest(&serde_json::to_vec(&(
            "rust-ai-multi-authority-delta-v1",
            &primary_root_sha256,
            &primary,
            &reviews,
            all,
        ))?);
        Ok(MultiDeltaAuthorityReview {
            primary_root_sha256,
            primary,
            peers: reviews,
            all_known_tombstones_preserved: all,
            review_sha256: hash,
            distributed_authority_authenticated: false,
        })
    }
    pub async fn restore_encrypted_delta_multi_authority(
        &mut self,
        peers: &mut [&mut SharedCas],
        base: &Path,
        delta: &Path,
        scratch: &Path,
        destination: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        expected: &MultiDeltaAuthorityReview,
        max: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.all_known_tombstones_preserved {
            return Err(Error::State);
        }
        let base = canonical(base)?;
        let delta = canonical(delta)?;
        let scratch = canonical(scratch)?;
        let dst = canonical(destination)?;
        check_roots(self, peers, &[&base, &delta, &scratch, &dst])?;
        let fresh = self
            .preview_multi_delta_authority_restore(
                peers,
                &base,
                &delta,
                &scratch,
                base_key,
                new_key,
                max,
                true,
                &mut progress,
            )
            .await?;
        if &fresh != expected || !fresh.all_known_tombstones_preserved {
            return Err(Error::Stale);
        }
        self.restore_encrypted_delta(
            &base,
            &delta,
            &dst,
            base_key,
            new_key,
            &fresh.primary,
            max,
            margin,
            true,
            progress,
        )
        .await
    }
}
