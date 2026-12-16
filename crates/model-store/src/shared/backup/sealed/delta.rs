//! One encrypted full base + one encrypted differential. Different key IDs
//! are supported, but both keys must remain available until dependent copies
//! expire. No implicit key revocation, plaintext export, or chain of deltas.
use super::super::incremental::{IncrementalPlan, derive, tombstones};
use super::*;
const DELTA: &str = "delta.enc";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncryptedDeltaPlan {
    pub base_bundle_id: String,
    pub base_key_id: String,
    pub new_key_id: String,
    pub logical: IncrementalPlan,
    pub plan_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeltaManifest {
    version: u32,
    bundle_id: String,
    plan: EncryptedDeltaPlan,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncryptedDelta {
    pub bundle_id: String,
    pub plan: EncryptedDeltaPlan,
    pub encrypted_bytes: u64,
    pub authenticated_frames: bool,
    pub sqlite_semantics_checked: bool,
    pub base_required: bool,
    pub routing_reactivated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncryptedDeltaReview {
    pub backup: EncryptedDelta,
    pub authority: RestoreReview,
    pub review_sha256: String,
}
fn context() -> [u8; 32] {
    Sha256::digest(b"rust-ai-cas-sealed-differential-manifest-v1").into()
}
fn plan(
    base: &SealedManifest,
    current: &BackupPlan,
    new_key: &BackupKey,
    max: u64,
) -> Result<EncryptedDeltaPlan> {
    let logical = derive(&base.logical, current, max)?;
    let plan_sha256 = digest(&serde_json::to_vec(&(
        "rust-ai-sealed-delta-plan-v1",
        &base.bundle_id,
        &base.key_id,
        new_key.id(),
        &logical,
    ))?);
    Ok(EncryptedDeltaPlan {
        base_bundle_id: base.bundle_id.clone(),
        base_key_id: base.key_id.clone(),
        new_key_id: new_key.id().into(),
        logical,
        plan_sha256,
    })
}
fn payloads(m: &DeltaManifest) -> impl Iterator<Item = &Payload> {
    std::iter::once(&m.plan.logical.current.database).chain(m.plan.logical.added.iter())
}
// Reuse the full format's per-object codec, with the unique delta bundle ID
// and ordinal. The delta manifest has its own authenticated context.
fn carrier(m: &DeltaManifest) -> SealedManifest {
    SealedManifest {
        version: 1,
        bundle_id: m.bundle_id.clone(),
        key_id: m.plan.new_key_id.clone(),
        logical: m.plan.logical.current.clone(),
    }
}
fn report(m: &DeltaManifest, bytes: u64, semantic: bool) -> EncryptedDelta {
    EncryptedDelta {
        bundle_id: m.bundle_id.clone(),
        plan: m.plan.clone(),
        encrypted_bytes: bytes,
        authenticated_frames: true,
        sqlite_semantics_checked: semantic,
        base_required: true,
        routing_reactivated: false,
    }
}
fn read_delta(
    root: &Path,
    base: &SealedManifest,
    key: &BackupKey,
    max: u64,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<(DeltaManifest, EncryptedDelta)> {
    let path = root.join(DELTA);
    let mut bytes = existing(&path)?.len();
    if bytes > encoded_len(MAX_MANIFEST)? {
        return Err(Error::Limit);
    }
    let mut raw = Zeroizing::new(Vec::new());
    let p = open_stream(
        key,
        &context(),
        File::open(path)?,
        &mut *raw,
        MAX_MANIFEST,
        None,
        |_| true,
    )?;
    if bytes != encoded_len(p.bytes)? {
        return Err(Error::Integrity);
    }
    let m: DeltaManifest = serde_json::from_slice(&raw)?;
    require_id(&m.bundle_id)?;
    if m.version != 1
        || m.bundle_id == base.bundle_id
        || plan(base, &m.plan.logical.current, key, max)? != m.plan
    {
        return Err(Error::Integrity);
    }
    let mut allowed: BTreeSet<_> = payloads(&m)
        .enumerate()
        .map(|(i, _)| object_name(i))
        .collect();
    allowed.insert(DELTA.into());
    allowed.insert("shared-cas.lock".into());
    for e in fs::read_dir(root)? {
        let e = e?;
        let n = e.file_name().into_string().map_err(|_| Error::UnsafePath)?;
        if !allowed.remove(&n) {
            return Err(Error::UnsafePath);
        }
        existing(&e.path())?;
    }
    if !allowed.is_empty() {
        return Err(Error::Missing);
    }
    let c = carrier(&m);
    for (i, p) in payloads(&m).enumerate() {
        decode_object(root, key, &c, i, p, io::sink(), |n| progress(i, n))?;
        bytes = bytes
            .checked_add(encoded_len(p.bytes)?)
            .ok_or(Error::Limit)?;
    }
    let r = report(&m, bytes, false);
    Ok((m, r))
}
fn temp_index(
    root: &Path,
    bundle: &Path,
    key: &BackupKey,
    m: &SealedManifest,
    progress: impl FnMut(u64) -> bool,
) -> Result<NamedTempFile> {
    let mut f = NamedTempFile::new_in(root)?;
    decode_object(
        bundle,
        key,
        m,
        0,
        &m.logical.database,
        f.as_file_mut(),
        progress,
    )?;
    f.as_file().sync_all()?;
    Ok(f)
}
async fn base_preserved(base: &Path, candidate: &Path) -> Result<()> {
    let mut a = readonly(base).await?;
    let mut b = readonly(candidate).await?;
    if !tombstones(&mut a, &mut b).await?.is_empty() {
        return Err(Error::Stale);
    }
    a.close().await.map_err(db)?;
    b.close().await.map_err(db)?;
    Ok(())
}
fn review(report: EncryptedDelta, authority: RestoreReview) -> Result<EncryptedDeltaReview> {
    let review_sha256 = digest(&serde_json::to_vec(&(
        "rust-ai-sealed-delta-review-v1",
        &report,
        &authority.review_sha256,
    ))?);
    Ok(EncryptedDeltaReview {
        backup: report,
        authority,
        review_sha256,
    })
}
fn distinct(roots: &[&Path]) -> Result<()> {
    for (i, a) in roots.iter().enumerate() {
        for b in &roots[i + 1..] {
            separate(a, b)?;
        }
    }
    Ok(())
}
fn canonical(p: &Path) -> Result<PathBuf> {
    private_dir(p)?;
    Ok(p.canonicalize()?)
}
fn scratch_capacity(root: &Path, a: u64, b: u64) -> Result<()> {
    if fs2::available_space(root)? < a.checked_add(b).ok_or(Error::Limit)? {
        return Err(Error::Quota);
    }
    Ok(())
}
impl SharedCas {
    pub async fn preview_encrypted_delta(
        &mut self,
        base: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        at: u64,
        max: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedDeltaPlan> {
        let base = canonical(base)?;
        separate(&self.root, &base)?;
        let (base, _l) = lock(&base)?;
        let (m, _) = verify_encrypted_locked(&base, base_key, max, &mut progress)?;
        let current = self.preview_backup(at, max, progress).await?;
        plan(&m, &current, new_key, max)
    }
    /// Export directly from the current root. Only new encrypted blobs and
    /// the current encrypted index are stored. Scratch contains only a
    /// temporary base index, explicitly authorized for tombstone comparison.
    pub async fn export_encrypted_delta(
        &mut self,
        base: &Path,
        destination: &Path,
        scratch: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        expected: &EncryptedDeltaPlan,
        max: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedDelta> {
        if !confirmed {
            return Err(Error::State);
        }
        let base = canonical(base)?;
        let dst = canonical(destination)?;
        let scratch = canonical(scratch)?;
        distinct(&[&self.root, &base, &dst, &scratch])?;
        let (base, _bl) = lock(&base)?;
        let (dst, _dl) = lock(&dst)?;
        let (scratch, _sl) = lock(&scratch)?;
        empty_locked(&dst)?;
        empty_locked(&scratch)?;
        let (old, _) = verify_encrypted_locked(&base, base_key, max, &mut progress)?;
        let current = self
            .preview_backup(expected.logical.current.recorded_ms, max, &mut progress)
            .await?;
        let fresh = plan(&old, &current, new_key, max)?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        scratch_capacity(&scratch, old.logical.database.bytes, 0)?;
        let base_index = temp_index(&scratch, &base, base_key, &old, |n| progress(0, n))?;
        checked_index(base_index.path(), &old).await?;
        base_preserved(base_index.path(), &self.root.join("index.sqlite")).await?;
        let m = DeltaManifest {
            version: 1,
            bundle_id: digest(&random::<32>()?),
            plan: fresh,
        };
        let raw = Zeroizing::new(serde_json::to_vec(&m)?);
        if raw.len() as u64 > MAX_MANIFEST {
            return Err(Error::Limit);
        }
        let mut stored = encoded_len(raw.len() as u64)?;
        for p in payloads(&m) {
            stored = stored
                .checked_add(encoded_len(p.bytes)?)
                .ok_or(Error::Limit)?;
        }
        if fs2::available_space(&dst)? < stored.checked_add(margin).ok_or(Error::Limit)? {
            return Err(Error::Quota);
        }
        let c = carrier(&m);
        write_object(
            &self.root.join("index.sqlite"),
            &dst,
            new_key,
            &c,
            0,
            &current.database,
            |n| progress(0, n),
        )?;
        for (i, p) in m.plan.logical.added.iter().enumerate() {
            write_object(
                &blob_path(&self.root, &p.sha256)?,
                &dst,
                new_key,
                &c,
                i + 1,
                p,
                |n| progress(i + 1, n),
            )?;
        }
        for (i, p) in payloads(&m).enumerate() {
            decode_object(&dst, new_key, &c, i, p, io::sink(), |n| progress(i, n))?;
        }
        let mut tmp = NamedTempFile::new_in(&dst)?;
        seal_stream(
            new_key,
            &context(),
            raw.as_slice(),
            tmp.as_file_mut(),
            raw.len() as u64,
            |_| true,
        )?;
        publish(tmp, &dst.join(DELTA))?;
        let (verified, r) = read_delta(&dst, &old, new_key, max, |_, _| true)?;
        if verified != m || r.encrypted_bytes != stored {
            return Err(Error::Integrity);
        }
        Ok(report(&m, stored, true))
    }
    /// Cryptographic verification of both bundles. No SQLite semantics or
    /// authority checks until the explicitly authorized restore review.
    pub fn verify_encrypted_delta(
        base: &Path,
        delta: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        max: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedDelta> {
        let base = canonical(base)?;
        let delta = canonical(delta)?;
        distinct(&[&base, &delta])?;
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let (old, _) = verify_encrypted_locked(&base, base_key, max, &mut progress)?;
        Ok(read_delta(&delta, &old, new_key, max, progress)?.1)
    }
    pub async fn preview_encrypted_delta_restore(
        &mut self,
        base: &Path,
        delta: &Path,
        scratch: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        max: u64,
        confirmed_scratch: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<EncryptedDeltaReview> {
        if !confirmed_scratch {
            return Err(Error::State);
        }
        let base = canonical(base)?;
        let delta = canonical(delta)?;
        let scratch = canonical(scratch)?;
        distinct(&[&self.root, &base, &delta, &scratch])?;
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let (scratch, _sl) = lock(&scratch)?;
        empty_locked(&scratch)?;
        let (old, _) = verify_encrypted_locked(&base, base_key, max, &mut progress)?;
        let (m, r) = read_delta(&delta, &old, new_key, max, &mut progress)?;
        let c = carrier(&m);
        scratch_capacity(
            &scratch,
            old.logical.database.bytes,
            c.logical.database.bytes,
        )?;
        let a = temp_index(&scratch, &base, base_key, &old, |n| progress(0, n))?;
        let b = temp_index(&scratch, &delta, new_key, &c, |n| progress(0, n))?;
        checked_index(a.path(), &old).await?;
        checked_index(b.path(), &c).await?;
        base_preserved(a.path(), b.path()).await?;
        let authority = review_restore(
            self,
            b.path(),
            c.logical.schema_version,
            &m.plan.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        review(report(&m, r.encrypted_bytes, true), authority)
    }
    /// Restore current set only, never union base and delta. Both encrypted
    /// sources and the current authority stay locked through publication.
    pub async fn restore_encrypted_delta(
        &mut self,
        base: &Path,
        delta: &Path,
        destination: &Path,
        base_key: &BackupKey,
        new_key: &BackupKey,
        expected: &EncryptedDeltaReview,
        max: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.authority.known_tombstones_preserved {
            return Err(Error::State);
        }
        let base = canonical(base)?;
        let delta = canonical(delta)?;
        let dst = canonical(destination)?;
        distinct(&[&self.root, &base, &delta, &dst])?;
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let (dst, dest_lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let (old, _) = verify_encrypted_locked(&base, base_key, max, &mut progress)?;
        let (m, r) = read_delta(&delta, &old, new_key, max, &mut progress)?;
        let c = carrier(&m);
        capacity(
            &dst,
            &c.logical,
            margin
                .checked_add(old.logical.database.bytes)
                .ok_or(Error::Limit)?,
        )?;
        let a = temp_index(&dst, &base, base_key, &old, |n| progress(0, n))?;
        let b = temp_index(&dst, &delta, new_key, &c, |n| progress(0, n))?;
        checked_index(a.path(), &old).await?;
        checked_index(b.path(), &c).await?;
        base_preserved(a.path(), b.path()).await?;
        let authority = review_restore(
            self,
            b.path(),
            c.logical.schema_version,
            &m.plan.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        let fresh = review(report(&m, r.encrypted_bytes, true), authority)?;
        if &fresh != expected || !fresh.authority.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        drop(a);
        ensure_dir(&dst.join("blobs"))?;
        ensure_dir(&dst.join("staging"))?;
        let added: BTreeMap<_, _> = m
            .plan
            .logical
            .added
            .iter()
            .enumerate()
            .map(|(i, p)| (&p.sha256, i + 1))
            .collect();
        let reused: BTreeMap<_, _> = old
            .logical
            .blobs
            .iter()
            .enumerate()
            .map(|(i, p)| (&p.sha256, i + 1))
            .collect();
        for (i, p) in c.logical.blobs.iter().enumerate() {
            let out = create_blob_dir(&dst, &p.sha256)?;
            let mut object = NamedTempFile::new_in(out.parent().ok_or(Error::UnsafePath)?)?;
            if let Some(ordinal) = added.get(&p.sha256) {
                decode_object(
                    &delta,
                    new_key,
                    &c,
                    *ordinal,
                    p,
                    object.as_file_mut(),
                    |n| progress(i + 1, n),
                )?;
            } else {
                let ordinal = *reused.get(&p.sha256).ok_or(Error::Integrity)?;
                decode_object(
                    &base,
                    base_key,
                    &old,
                    ordinal,
                    p,
                    object.as_file_mut(),
                    |n| progress(i + 1, n),
                )?;
            }
            publish(object, &out)?;
        }
        #[cfg(unix)]
        {
            File::open(dst.join("blobs"))?.sync_all()?;
            File::open(&dst)?.sync_all()?;
        }
        publish(b, &dst.join("index.sqlite"))?;
        let mut conn = connect(&dst).await?;
        quiescent(&mut conn, SCHEMA_VERSION).await?;
        if expected_blobs(&mut conn, &dst).await? != c.logical.blobs {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: dest_lock,
            root: dst,
            conn,
        })
    }
}
