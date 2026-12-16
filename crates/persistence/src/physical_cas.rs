//! Instance-leased, private local CAS for trusted in-process callers.
//! Hash possession is not access authority. No pathname input, download,
//! runtime handle, encryption, GC or hostile same-UID filesystem guarantee.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::storage::{private_directory, regular_if_exists, source_stamp, sync_published_parent};
use crate::{CasObject, Instance, PreferenceScope, Result, StoreError};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const ROOT: &str = "cas-v1";
const MAX_ENTRIES: usize = 100_000;
pub const MAX_CAS_INLINE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CasPhysicalLimits {
    pub max_blob_bytes: u64,
    pub max_committed_bytes: u64,
    pub max_entries: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedBlob {
    pub hash: [u8; 32],
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CasAuditLimits {
    pub max_entries: usize,
    pub max_verify_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CasAudit {
    pub tracked: u64,
    pub verified: u64,
    pub missing: u64,
    pub corrupt: u64,
    pub untracked: u64,
    pub untracked_bytes: u64,
    pub staging_entries: u64,
    pub staging_bytes: u64,
    pub physical_bytes: u64,
    pub verified_bytes: u64,
    pub pending_sweeps: u64,
}
impl CasAudit {
    /// Clean means agreement for this bounded observational scan, not backup
    /// authorization, authenticated content, or permission to delete.
    pub fn clean(&self) -> bool {
        self.missing == 0
            && self.corrupt == 0
            && self.untracked == 0
            && self.staging_entries == 0
            && self.pending_sweeps == 0
    }
}
struct Layout {
    blobs: PathBuf,
    staging: PathBuf,
}
pub(super) fn check_entries(n: usize) -> Result<()> {
    if n == 0 || n > MAX_ENTRIES {
        Err(StoreError::CasLimit)
    } else {
        Ok(())
    }
}
fn checked_add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(StoreError::CasLimit)
}
fn physical_limits(l: CasPhysicalLimits, b: u64) -> Result<()> {
    check_entries(l.max_entries)?;
    if l.max_blob_bytes == 0
        || l.max_committed_bytes == 0
        || b > l.max_blob_bytes
        || b > l.max_committed_bytes
    {
        return Err(StoreError::CasLimit);
    }
    int(b)?;
    Ok(())
}
fn ensure_private(p: &Path) -> Result<()> {
    #[cfg(unix)]
    let result = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(p)
    };
    #[cfg(not(unix))]
    let result = fs::create_dir(p);
    match result {
        Ok(()) => {
            private_directory(p)?;
            let parent = p.parent().ok_or(StoreError::UnsafePath)?;
            sync_published_parent(parent)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => private_directory(p)?,
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
/// Any CAS layout, even empty/partially initialized, blocks SQLite-only
/// fixture copy/restore. Do not silently attach orphan bytes to a new DB.
pub(super) fn cas_layout_present(dir: &Path) -> Result<bool> {
    private_directory(dir)?;
    let root = dir.join(ROOT);
    match fs::symlink_metadata(&root) {
        Ok(_) => {
            private_directory(&root)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn layout(dir: &Path, create: bool) -> Result<Option<Layout>> {
    private_directory(dir)?;
    let root = dir.join(ROOT);
    if create {
        ensure_private(&root)?;
    } else if !cas_layout_present(dir)? {
        return Ok(None);
    }
    let blobs = root.join("blobs");
    let staging = root.join("staging");
    if create {
        ensure_private(&blobs)?;
        ensure_private(&staging)?;
    } else {
        private_directory(&blobs)?;
        private_directory(&staging)?;
    }
    // No silent acceptance of unknown layout/version contents.
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if entry.file_name().as_os_str() != std::ffi::OsStr::new("blobs")
            && entry.file_name().as_os_str() != std::ffi::OsStr::new("staging")
        {
            return Err(StoreError::UnsafePath);
        }
    }
    Ok(Some(Layout { blobs, staging }))
}
fn name(hash: &[u8; 32]) -> String {
    hash.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat()
}
fn parse_name(s: &str) -> Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StoreError::UnsafePath);
    }
    let mut hash = [0; 32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| StoreError::UnsafePath)?;
    }
    if !valid_hash(&hash) {
        return Err(StoreError::Integrity);
    }
    Ok(hash)
}
fn scan_blobs(l: &Layout, limit: usize) -> Result<(BTreeMap<[u8; 32], u64>, u64)> {
    let mut entries = BTreeMap::new();
    let mut total = 0;
    for entry in fs::read_dir(&l.blobs)? {
        if entries.len() >= limit {
            return Err(StoreError::CasLimit);
        }
        let entry = entry?;
        let hash = parse_name(entry.file_name().to_str().ok_or(StoreError::UnsafePath)?)?;
        if !regular_if_exists(&entry.path())? {
            return Err(StoreError::SourceChanged);
        }
        let size = fs::symlink_metadata(entry.path())?.len();
        total = checked_add(total, size)?;
        if entries.insert(hash, size).is_some() {
            return Err(StoreError::Integrity);
        }
    }
    Ok((entries, total))
}
fn scan_staging(l: &Layout, limit: usize) -> Result<(u64, u64)> {
    let mut count = 0;
    let mut total = 0;
    for entry in fs::read_dir(&l.staging)? {
        if count >= limit as u64 {
            return Err(StoreError::CasLimit);
        }
        let entry = entry?;
        if !regular_if_exists(&entry.path())? {
            return Err(StoreError::SourceChanged);
        }
        total = checked_add(total, fs::symlink_metadata(entry.path())?.len())?;
        count += 1;
    }
    Ok((count, total))
}
/// Exact-length bounded copy; no output beyond expected size, reject trailing
/// bytes, check cancellation before I/O and after each chunk. Blocking input
/// itself is a caller responsibility (offline only).
fn copy_exact(
    mut input: impl Read,
    mut output: impl Write,
    expected: VerifiedBlob,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = expected.bytes;
    let mut buffer = [0; 64 * 1024];
    if !progress(0) {
        return Err(StoreError::CasCancelled);
    }
    while remaining > 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        let got = input.read(&mut buffer[..n])?;
        if got == 0 {
            return Err(StoreError::CasContentMismatch);
        }
        output.write_all(&buffer[..got])?;
        hash.update(&buffer[..got]);
        remaining -= got as u64;
        if !progress(expected.bytes - remaining) {
            return Err(StoreError::CasCancelled);
        }
    }
    if input.read(&mut buffer[..1])? != 0 {
        return Err(StoreError::CasContentMismatch);
    }
    let actual: [u8; 32] = hash.finalize().into();
    if actual != expected.hash {
        return Err(StoreError::CasContentMismatch);
    }
    Ok(())
}
/// Private persistence helper. Caller must already resolve an exact live
/// scoped CAS ref and its byte count in the current DB transaction. Never
/// call with a digest received directly from an IPC worker or model.
pub(super) fn read_verified_blob(directory:&Path,expected:VerifiedBlob,max_bytes:u64)->Result<Vec<u8>>{
    if !valid_hash(&expected.hash)||expected.bytes>max_bytes||expected.bytes>MAX_CAS_INLINE_BYTES{
        return Err(StoreError::CasLimit);
    }
    let l=layout(directory,false)?.ok_or(StoreError::CasBlobMissing)?;
    let mut data=Vec::new();
    data.try_reserve_exact(usize::try_from(expected.bytes).map_err(|_|StoreError::CasLimit)?)
        .map_err(|_|StoreError::CasLimit)?;
    verify_path(&l.blobs.join(name(&expected.hash)),expected,&mut data)?;
    Ok(data)
}
fn verify_path(path: &Path, expected: VerifiedBlob, output: impl Write) -> Result<()> {
    if !regular_if_exists(path)? {
        return Err(StoreError::CasBlobMissing);
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.len() != expected.bytes {
        return Err(StoreError::CasContentMismatch);
    }
    let before = source_stamp(&meta)?;
    let mut input = File::open(path)?;
    if source_stamp(&input.metadata()?)? != before {
        return Err(StoreError::SourceChanged);
    }
    copy_exact(&mut input, output, expected, |_| true)?;
    if source_stamp(&input.metadata()?)? != before
        || source_stamp(&fs::symlink_metadata(path)?)? != before
    {
        return Err(StoreError::SourceChanged);
    }
    Ok(())
}
/// Materialize only authenticated, digest-addressed fixture bytes in a
/// newly owned private staging directory. Never accept names from a payload.
pub(super) fn stage_fixture_bundle_objects(
    dir: &Path,
    archive: &crate::OpenedLabBackup,
) -> Result<()> {
    let layout = layout(dir, true)?.ok_or(StoreError::Integrity)?;
    for (hash, bytes) in archive.blobs() {
        let path = layout.blobs.join(name(hash));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        verify_path(
            &path,
            VerifiedBlob {
                hash: *hash,
                bytes: bytes.len() as u64,
            },
            io::sink(),
        )?;
    }
    sync_published_parent(&layout.blobs)
}

/// Reserve the CAS root with exclusive creation, so a pre-existing store
/// cannot be replaced. The caller holds the instance lease throughout.
/// Only this newly created root receives the two verified directories.
pub(super) fn publish_fixture_bundle_objects(stage: &Path, dir: &Path) -> Result<()> {
    let original = layout(stage, false)?.ok_or(StoreError::Integrity)?;
    let root = dir.join(ROOT);
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&root)?;
    private_directory(&root)?;
    fs::rename(original.staging, root.join("staging"))?;
    fs::rename(original.blobs, root.join("blobs"))?;
    sync_published_parent(&root)?;
    sync_published_parent(dir)
}

/// Reuse exact size/hash and path checks without exposing or copying bytes.
pub(super) fn verify_backup_candidates(
    dir: &Path,
    blobs: &[VerifiedBlob],
) -> Result<(usize, usize, usize)> {
    let Some(layout) = layout(dir, false)? else {
        return Ok((0, blobs.len(), 0));
    };
    if fs::read_dir(&layout.staging)?.next().transpose()?.is_some() {
        return Err(StoreError::BackupInventoryUnavailable);
    }
    let (mut verified, mut missing, mut corrupt) = (0, 0, 0);
    for &blob in blobs {
        match verify_path(&layout.blobs.join(name(&blob.hash)), blob, io::sink()) {
            Ok(()) => verified += 1,
            Err(StoreError::CasBlobMissing) => missing += 1,
            Err(StoreError::CasContentMismatch) => corrupt += 1,
            Err(error) => return Err(error),
        }
    }
    Ok((verified, missing, corrupt))
}
/// Read only the bounded, listed candidates; reject rather than skip any
/// missing/corrupt object. The caller holds the instance lease and sums sizes.
pub(super) fn read_backup_candidates(
    dir: &Path,
    blobs: &[VerifiedBlob],
) -> Result<Vec<zeroize::Zeroizing<Vec<u8>>>> {
    let layout = layout(dir, false)?.ok_or(StoreError::CasBlobMissing)?;
    if fs::read_dir(&layout.staging)?.next().transpose()?.is_some() {
        return Err(StoreError::BackupInventoryUnavailable);
    }
    let mut result = Vec::with_capacity(blobs.len());
    for &blob in blobs {
        let size = usize::try_from(blob.bytes).map_err(|_| StoreError::CasLimit)?;
        let mut bytes = zeroize::Zeroizing::new(vec![0; size]);
        verify_path(&layout.blobs.join(name(&blob.hash)), blob, &mut bytes[..])?;
        result.push(bytes);
    }
    Ok(result)
}
/// Publish bytes and register scoped metadata in a caller-owned transaction.
/// Rollback may leave a physical orphan; never unlink it on failure.
pub(super) async fn put_physical_ref_on<
    R: Read,
    F: FnMut(u64) -> bool,
    T,
    I: FnOnce(&Path) -> Result<T>,
>(
    directory: &Path,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
    o: &CasObject,
    expected: VerifiedBlob,
    now: u64,
    pinned: bool,
    limits: CasPhysicalLimits,
    input: R,
    progress: F,
    inspect: I,
) -> Result<T> {
    if !valid_id(&o.id) || !valid_hash(&expected.hash) {
        return Err(StoreError::CasTransition);
    }
    physical_limits(limits, expected.bytes)?;
    let at = int(now)?;
    let size = int(expected.bytes)?;
    let (kind, id) = scope.parts();
    let prior:Option<(Option<Vec<u8>>,i64,Option<i64>,i64)>=sqlx::query_as("SELECT blob_hash,created_ms,deleted_ms,pinned FROM cas_ref WHERE owner_id=? AND scope_kind=? AND scope_id=? AND namespace=? AND object_id=?")
            .bind(owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).fetch_optional(&mut **tx).await?;
    let pin = if pinned { 1_i64 } else { 0_i64 };
    let retry = match prior {
        None => false,
        Some((Some(h), created, None, p))
            if h.as_slice() == expected.hash.as_slice() && created == at && p == pin =>
        {
            true
        }
        Some(_) => return Err(StoreError::CasTransition),
    };
    let metadata: Option<(i64, i64)> =
        sqlx::query_as("SELECT bytes,committed_ms FROM cas_blob WHERE hash=?")
            .bind(expected.hash.as_slice())
            .fetch_optional(&mut **tx)
            .await?;
    if metadata.is_some_and(|(b, t)| b != size || t < 0 || t > at) || retry && metadata.is_none() {
        return Err(StoreError::CasTransition);
    }
    let persistent = crate::cas_retention::quota_on(tx, owner, scope, expected, now, retry).await?;
    let l = layout(directory, true)?.ok_or(StoreError::Integrity)?;
    let (entries, committed) = scan_blobs(&l, limits.max_entries)?;
    let existing = entries.get(&expected.hash).copied();
    if existing.is_some_and(|b| b != expected.bytes) {
        return Err(StoreError::CasContentMismatch);
    }
    let required = if existing.is_some() {
        committed
    } else {
        if entries.len() >= limits.max_entries {
            return Err(StoreError::CasLimit);
        }
        checked_add(committed, expected.bytes)?
    };
    if required > limits.max_committed_bytes {
        return Err(StoreError::CasLimit);
    }
    // Stale staging remains visible to audit. Bound staging separately;
    // never silently clear another interrupted operation's bytes.
    let (staged_count, staged_bytes) = scan_staging(&l, limits.max_entries)?;
    if staged_count >= limits.max_entries as u64
        || checked_add(staged_bytes, expected.bytes)? > limits.max_committed_bytes
    {
        return Err(StoreError::CasLimit);
    }
    if let Some(q) = persistent {
        let peak = checked_add(checked_add(committed, staged_bytes)?, expected.bytes)?;
        let peak_entries = checked_add(checked_add(entries.len() as u64, staged_count)?, 1)?;
        let free_required = checked_add(q.min_free_bytes, expected.bytes)?;
        if expected.bytes > q.max_blob_bytes
            || peak > q.max_total_bytes
            || checked_add(staged_bytes, expected.bytes)? > q.max_staging_bytes
            || peak_entries > u64::from(q.max_entries)
            || fs2::available_space(&l.staging)? < free_required
        {
            return Err(StoreError::CasLimit);
        }
    }
    let mut staged = tempfile::NamedTempFile::new_in(&l.staging)?;
    copy_exact(input, staged.as_file_mut(), expected, progress)?;
    staged.as_file().sync_all()?;
    // Rehash the staged bytes before any metadata is published.
    verify_path(staged.path(), expected, io::sink())?;
    let inspected = inspect(staged.path())?;
    let dest = l.blobs.join(name(&expected.hash));
    if existing.is_some() {
        verify_path(&dest, expected, io::sink())?;
        drop(staged);
    } else {
        staged
            .persist_noclobber(&dest)
            .map_err(|e| StoreError::Io(e.error))?;
    }
    // Repeat the directory sync even for reuse: a prior attempt may have
    // returned PublicationDurabilityUnknown. No replacement or unlink.
    sync_published_parent(&l.blobs)?;
    sync_published_parent(&l.staging)?;
    verify_path(&dest, expected, io::sink())?;

    let recorded=async {
        if metadata.is_none(){
            sqlx::query("INSERT INTO cas_blob(hash,bytes,committed_ms) VALUES(?,?,?)").bind(expected.hash.as_slice()).bind(size).bind(at).execute(&mut **tx).await?;
        }
        if !retry {
            sqlx::query("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms,pinned) VALUES(?,?,?,?,?,?,?,?)")
                .bind(owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(expected.hash.as_slice()).bind(at).bind(pin).execute(&mut **tx).await?;
        }
        Ok::<(),sqlx::Error>(())
    }.await;
    recorded.map_err(|_| StoreError::CasMetadataCommitUnknown)?;
    Ok(inspected)
}

impl Instance {
    /// Ingest bytes explicitly supplied by a trusted host. Always verify the
    /// complete input, even on dedup/retry; no linking by hash alone.
    /// Preflight live scope, identity and quota; publish no-clobber on the same
    /// filesystem, flush, then commit metadata. A crash/DB failure can leave
    /// an orphan (never delete on error). Exact retry can adopt verified bytes.
    /// No new runtime or async worker; blocking I/O is intentional offline.
    pub async fn import_cas_bytes<R: Read, F: FnMut(u64) -> bool>(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected: VerifiedBlob,
        now: u64,
        pinned: bool,
        limits: CasPhysicalLimits,
        input: R,
        progress: F,
    ) -> Result<VerifiedBlob> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            scope,
            o,
            expected,
            now,
            pinned,
            limits,
            input,
            progress,
            |_| Ok(()),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(expected)
    }

    /// Verify the physical blob behind a specific live scoped reference.
    /// Never returns a path or opens another scope based on a supplied digest.
    pub async fn verify_cas_blob(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        max_bytes: u64,
    ) -> Result<VerifiedBlob> {
        let (hash, bytes) = self.scoped_blob(uid, scope, o, expected_hash).await?;
        if bytes > max_bytes {
            return Err(StoreError::CasLimit);
        }
        let l = layout(&self.directory, false)?.ok_or(StoreError::CasBlobMissing)?;
        let expected = VerifiedBlob { hash, bytes };
        verify_path(&l.blobs.join(name(&hash)), expected, io::sink())?;
        Ok(expected)
    }
    /// Inspect a bounded prefix using the same open handle that is then
    /// hashed in full. Return the inspection only after digest and identity
    /// verification. Internal offline consumers only; never returns a handle.
    pub(super) async fn inspect_verified_cas_blob<T, F: FnOnce(&mut File) -> Result<T>>(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        max_bytes: u64,
        inspect: F,
    ) -> Result<(VerifiedBlob, T)> {
        let (hash, bytes) = self.scoped_blob(uid, scope, o, expected_hash).await?;
        if bytes > max_bytes {
            return Err(StoreError::CasLimit);
        }
        let l = layout(&self.directory, false)?.ok_or(StoreError::CasBlobMissing)?;
        let path = l.blobs.join(name(&hash));
        if !regular_if_exists(&path)? {
            return Err(StoreError::CasBlobMissing);
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.len() != bytes {
            return Err(StoreError::CasContentMismatch);
        }
        let stamp = source_stamp(&meta)?;
        let mut file = File::open(&path)?;
        if source_stamp(&file.metadata()?)? != stamp {
            return Err(StoreError::SourceChanged);
        }
        let value = inspect(&mut file)?;
        file.seek(SeekFrom::Start(0))?;
        let expected = VerifiedBlob { hash, bytes };
        copy_exact(&mut file, io::sink(), expected, |_| true)?;
        if source_stamp(&file.metadata()?)? != stamp
            || source_stamp(&fs::symlink_metadata(&path)?)? != stamp
        {
            return Err(StoreError::SourceChanged);
        }
        Ok((expected, value))
    }
    /// Small payloads only: no bytes escape until the entire digest and size
    /// have been checked. Larger artifacts need a separate leased streaming
    /// consumer; no unverified output, raw file path or runtime handle.
    pub async fn read_cas_bytes(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        max_bytes: u64,
    ) -> Result<Vec<u8>> {
        // Attachment payloads must pass the attachment/derivative identity
        // and revocation check, never just a raw CAS reference.
        if o.namespace == crate::CasNamespace::Attachment {
            return Err(StoreError::RetrievalTransition);
        }
        if o.namespace == crate::CasNamespace::Artifact {
            if let PreferenceScope::Session(session) = scope {
                let mut tx = self.pool.begin().await?;
                let owner = owner(&mut tx, uid, scope).await?;
                let restricted:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_item WHERE owner_id=? AND session_id=? AND content_ref=? AND category='attachment')")
                    .bind(&owner).bind(session.as_str()).bind(&o.id).fetch_one(&mut *tx).await?;
                tx.commit().await?;
                if restricted != 0 {
                    return Err(StoreError::ContextTransition);
                }
            }
        }
        self.read_scoped_cas_bytes(uid, scope, o, expected_hash, max_bytes)
            .await
    }
    pub(super) async fn read_attachment_cas_bytes(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        max_bytes: u64,
    ) -> Result<Vec<u8>> {
        if o.namespace != crate::CasNamespace::Attachment {
            return Err(StoreError::RetrievalTransition);
        }
        self.read_scoped_cas_bytes(uid, scope, o, expected_hash, max_bytes)
            .await
    }
    async fn read_scoped_cas_bytes(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected_hash: [u8; 32],
        max_bytes: u64,
    ) -> Result<Vec<u8>> {
        let (hash, bytes) = self.scoped_blob(uid, scope, o, expected_hash).await?;
        read_verified_blob(&self.directory,VerifiedBlob{hash,bytes},max_bytes)
    }
    async fn scoped_blob(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        o: &CasObject,
        expected: [u8; 32],
    ) -> Result<([u8; 32], u64)> {
        if !valid_id(&o.id) || !valid_hash(&expected) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row:Option<i64>=sqlx::query_scalar("SELECT b.bytes FROM cas_ref r JOIN cas_blob b ON b.hash=r.blob_hash WHERE r.owner_id=? AND r.scope_kind=? AND r.scope_id=? AND r.namespace=? AND r.object_id=? AND r.blob_hash=? AND r.deleted_ms IS NULL")
            .bind(&owner).bind(kind).bind(id).bind(o.namespace.as_str()).bind(&o.id).bind(expected.as_slice()).fetch_optional(&mut *tx).await?;
        let size = row.ok_or(StoreError::CasTransition)?;
        tx.commit().await?;
        Ok((expected, uint(size)?))
    }

    /// Local owner/operator only. Bounded complete inventory comparison under
    /// the instance lease. Reports counts, not a global digest list or paths.
    /// No repair, deletion, automatic reference creation, or backup approval.
    pub async fn audit_physical_cas(&self, uid: u32, limits: CasAuditLimits) -> Result<CasAudit> {
        check_entries(limits.max_entries)?;
        let mut tx = self.pool.begin().await?;
        let _owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let rows: Vec<(Vec<u8>, i64)> =
            sqlx::query_as("SELECT hash,bytes FROM cas_blob ORDER BY hash LIMIT ?")
                .bind(limits.max_entries as i64 + 1)
                .fetch_all(&mut *tx)
                .await?;
        if rows.len() > limits.max_entries {
            return Err(StoreError::CasLimit);
        }
        let l = layout(&self.directory, false)?;
        let (mut physical, total, stage, stage_bytes) = match l.as_ref() {
            Some(l) => {
                let (p, b) = scan_blobs(l, limits.max_entries)?;
                let (s, sb) = scan_staging(l, limits.max_entries)?;
                (p, b, s, sb)
            }
            None => (BTreeMap::new(), 0, 0, 0),
        };
        let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_orphan_pending")
            .fetch_one(&mut *tx)
            .await?;
        let mut report = CasAudit {
            tracked: rows.len() as u64,
            physical_bytes: total,
            staging_entries: stage,
            staging_bytes: stage_bytes,
            pending_sweeps: uint(pending)?,
            ..CasAudit::default()
        };
        let mut work = 0;
        for (hash, size) in rows {
            let hash = decode_hash(hash)?;
            let size = uint(size)?;
            match physical.remove(&hash) {
                None => report.missing += 1,
                Some(n) if n != size => report.corrupt += 1,
                Some(_) => {
                    work = checked_add(work, size)?;
                    if work > limits.max_verify_bytes {
                        return Err(StoreError::CasLimit);
                    }
                    let path = l
                        .as_ref()
                        .ok_or(StoreError::Integrity)?
                        .blobs
                        .join(name(&hash));
                    match verify_path(&path, VerifiedBlob { hash, bytes: size }, io::sink()) {
                        Ok(()) => {
                            report.verified += 1;
                            report.verified_bytes = checked_add(report.verified_bytes, size)?;
                        }
                        Err(StoreError::CasContentMismatch) => report.corrupt += 1,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        report.untracked = physical.len() as u64;
        for bytes in physical.values() {
            report.untracked_bytes = checked_add(report.untracked_bytes, *bytes)?;
        }
        tx.commit().await?;
        Ok(report)
    }
}

use crate::cas_retention::{
    CAS_ORPHAN_GRACE_MS, CasCleanupPreview, CasOrphanCandidate, CasOrphanMark, CasOrphanState,
    CasOrphanStatus, never_tracked, orphan_preview, orphan_review, orphan_status_on,
};
/// Sweep only inside the private CAS layout; unknown staging may represent
/// a failed publication, so refuse to delete until separately reconciled.
fn orphan_path(
    dir: &Path,
    blob: VerifiedBlob,
    limits: CasAuditLimits,
    require_present: bool,
) -> Result<(Layout, PathBuf, bool)> {
    check_entries(limits.max_entries)?;
    if blob.bytes > limits.max_verify_bytes {
        return Err(StoreError::CasLimit);
    }
    let l = layout(dir, false)?.ok_or(StoreError::CasBlobMissing)?;
    let (count, _) = scan_staging(&l, limits.max_entries)?;
    if count != 0 {
        return Err(StoreError::CasTransition);
    }
    let path = l.blobs.join(name(&blob.hash));
    let present = regular_if_exists(&path)?;
    if require_present && !present {
        return Err(StoreError::CasBlobMissing);
    }
    if present {
        verify_path(&path, blob, io::sink())?;
    }
    Ok((l, path, present))
}
impl Instance {
    /// Bounded dry-run: verify untracked files by their name/hash, distinguish
    /// them from tracked unreferenced metadata which remains protected.
    /// No unlink, tombstone, or implicit permission to sweep.
    pub async fn preview_cas_cleanup(
        &self,
        uid: u32,
        limits: CasAuditLimits,
    ) -> Result<CasCleanupPreview> {
        check_entries(limits.max_entries)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let tracked:Vec<(Vec<u8>,i64,i64)>=sqlx::query_as("SELECT b.hash,b.bytes,EXISTS(SELECT 1 FROM cas_ref r WHERE r.blob_hash=b.hash) FROM cas_blob b ORDER BY b.hash LIMIT ?")
            .bind(limits.max_entries as i64+1).fetch_all(&mut *tx).await?;
        if tracked.len() > limits.max_entries {
            return Err(StoreError::CasLimit);
        }
        let (mut physical, stage, stage_bytes) = match layout(&self.directory, false)? {
            Some(l) => {
                let (p, _) = scan_blobs(&l, limits.max_entries)?;
                let (s, b) = scan_staging(&l, limits.max_entries)?;
                (p, s, b)
            }
            None => (BTreeMap::new(), 0, 0),
        };
        let mut unreferenced = 0;
        let mut unreferenced_bytes = 0;
        for (hash, bytes, referenced) in tracked {
            let _ = physical.remove(&decode_hash(hash)?);
            if referenced == 0 {
                unreferenced += 1;
                unreferenced_bytes = checked_add(unreferenced_bytes, uint(bytes)?)?;
            }
        }
        let mut candidates = Vec::new();
        let mut verified = 0;
        if !physical.is_empty() {
            let l = layout(&self.directory, false)?.ok_or(StoreError::Integrity)?;
            for (hash, bytes) in physical {
                verified = checked_add(verified, bytes)?;
                if verified > limits.max_verify_bytes {
                    return Err(StoreError::CasLimit);
                }
                let pending:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_orphan_mark m LEFT JOIN cas_orphan_end e USING(owner_id,mark_id) WHERE m.hash=? AND e.mark_id IS NULL)")
                    .bind(hash.as_slice()).fetch_one(&mut *tx).await?;
                if pending != 0 {
                    continue;
                }
                let blob = VerifiedBlob { hash, bytes };
                verify_path(&l.blobs.join(name(&hash)), blob, io::sink())?;
                candidates.push(CasOrphanCandidate {
                    blob,
                    preview_hash: orphan_preview(&owner, blob),
                });
            }
        }
        tx.commit().await?;
        Ok(CasCleanupPreview {
            candidates,
            tracked_unreferenced: unreferenced,
            tracked_unreferenced_bytes: unreferenced_bytes,
            staging_entries: stage,
            staging_bytes: stage_bytes,
        })
    }
    /// Mark a specifically reviewed, still untracked physical file. Grace
    /// starts from this observation, never from mtime or a guessed age.
    pub async fn mark_cas_orphan(
        &mut self,
        uid: u32,
        id: &str,
        c: &CasOrphanCandidate,
        now: u64,
        limits: CasAuditLimits,
    ) -> Result<CasOrphanMark> {
        if !valid_id(id) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        if c.preview_hash != orphan_preview(&owner, c.blob) {
            return Err(StoreError::CasTransition);
        }
        never_tracked(&mut tx, c.blob).await?;
        orphan_path(&self.directory, c.blob, limits, true)?;
        let eligible_ms = now
            .checked_add(CAS_ORPHAN_GRACE_MS)
            .ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO cas_orphan_mark VALUES(?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(id)
            .bind(c.blob.hash.as_slice())
            .bind(int(c.blob.bytes)?)
            .bind(c.preview_hash.as_slice())
            .bind(int(now)?)
            .bind(int(eligible_ms)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(CasOrphanMark {
            id: id.into(),
            candidate: c.clone(),
            marked_ms: now,
            eligible_ms,
        })
    }
    pub async fn cas_orphan_status(&self, uid: u32, id: &str) -> Result<CasOrphanStatus> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let s = orphan_status_on(&mut tx, &owner, id).await?;
        tx.commit().await?;
        Ok(s)
    }
    /// Bounded recovery listing of all retained marks, including unresolved.
    pub async fn list_cas_orphan_status(
        &self,
        uid: u32,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<CasOrphanStatus>> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let ids:Vec<String>=sqlx::query_scalar("SELECT mark_id FROM cas_orphan_mark WHERE owner_id=? AND mark_id>? ORDER BY mark_id LIMIT ?").bind(&owner).bind(after.unwrap_or("")).bind(i64::from(limit)).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for id in ids {
            records.push(orphan_status_on(&mut tx, &owner, &id).await?);
        }
        tx.commit().await?;
        Ok(records)
    }
    pub async fn review_cas_orphan_sweep(
        &self,
        uid: u32,
        m: &CasOrphanMark,
        now: u64,
        limits: CasAuditLimits,
    ) -> Result<[u8; 32]> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let s = orphan_status_on(&mut tx, &owner, &m.id).await?;
        if s.mark != *m || s.state != CasOrphanState::Marked || now < m.eligible_ms {
            return Err(StoreError::CasTransition);
        }
        never_tracked(&mut tx, m.candidate.blob).await?;
        orphan_path(&self.directory, m.candidate.blob, limits, true)?;
        let digest = orphan_review(&owner, m);
        tx.commit().await?;
        Ok(digest)
    }
    /// Explicit manual sweep. Commit the intent before unlink; failure
    /// leaves an unresolved claim and blocks adoption, never retries.
    /// Absence receipt is observational, not secure erase/power-loss proof.
    pub async fn sweep_cas_orphan(
        &mut self,
        uid: u32,
        m: &CasOrphanMark,
        review: [u8; 32],
        evidence: [u8; 32],
        now: u64,
        limits: CasAuditLimits,
    ) -> Result<CasOrphanStatus> {
        if !valid_hash(&evidence) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let s = orphan_status_on(&mut tx, &owner, &m.id).await?;
        if s.mark != *m
            || s.state != CasOrphanState::Marked
            || now < m.eligible_ms
            || review != orphan_review(&owner, m)
        {
            return Err(StoreError::CasTransition);
        }
        never_tracked(&mut tx, m.candidate.blob).await?;
        orphan_path(&self.directory, m.candidate.blob, limits, true)?;
        sqlx::query("INSERT INTO cas_orphan_sweep VALUES(?,?,?,?,?)")
            .bind(&owner)
            .bind(&m.id)
            .bind(review.as_slice())
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        // Exclusive Instance lease and &mut writer. No guarantee against a
        // hostile same-UID process mutating the filesystem or raw database.
        let mut tx = self.pool.begin().await?;
        let s = orphan_status_on(&mut tx, &owner, &m.id).await?;
        if s.mark != *m || s.state != CasOrphanState::SweepPending {
            return Err(StoreError::CasTransition);
        }
        never_tracked(&mut tx, m.candidate.blob).await?;
        let (l, path, _) = orphan_path(&self.directory, m.candidate.blob, limits, true)?;
        fs::remove_file(&path)?;
        sync_published_parent(&l.blobs)?;
        if regular_if_exists(&path)? {
            return Err(StoreError::SourceChanged);
        }
        sqlx::query("INSERT INTO cas_orphan_end VALUES(?,?,'absence_observed',?,?)")
            .bind(&owner)
            .bind(&m.id)
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        let status = orphan_status_on(&mut tx, &owner, &m.id).await?;
        tx.commit().await?;
        Ok(status)
    }
    /// Cancel a mark even if the file was adopted or became corrupt.
    /// A claimed sweep cannot be cancelled without reconciliation.
    pub async fn cancel_cas_orphan_mark(
        &mut self,
        uid: u32,
        m: &CasOrphanMark,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&evidence) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let s = orphan_status_on(&mut tx, &owner, &m.id).await?;
        if s.mark != *m || s.state != CasOrphanState::Marked {
            return Err(StoreError::CasTransition);
        }
        sqlx::query("INSERT INTO cas_orphan_end VALUES(?,?,'cancelled',?,?)")
            .bind(&owner)
            .bind(&m.id)
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Explicit post-crash observation. Never unlink during recovery.
    /// Retained exact bytes permit a new mark after a fresh grace period.
    pub async fn reconcile_cas_orphan_sweep(
        &mut self,
        uid: u32,
        m: &CasOrphanMark,
        evidence: [u8; 32],
        now: u64,
        limits: CasAuditLimits,
    ) -> Result<CasOrphanStatus> {
        if !valid_hash(&evidence) {
            return Err(StoreError::CasTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let s = orphan_status_on(&mut tx, &owner, &m.id).await?;
        if s.mark != *m
            || s.state != CasOrphanState::SweepPending
            || s.sweep_ms.map_or(true, |t| t > now)
        {
            return Err(StoreError::CasTransition);
        }
        never_tracked(&mut tx, m.candidate.blob).await?;
        let (l, _, present) = orphan_path(&self.directory, m.candidate.blob, limits, false)?;
        if !present {
            sync_published_parent(&l.blobs)?;
        }
        let outcome = if present {
            "retained"
        } else {
            "absence_observed"
        };
        sqlx::query("INSERT INTO cas_orphan_end VALUES(?,?,?,?,?)")
            .bind(&owner)
            .bind(&m.id)
            .bind(outcome)
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        let status = orphan_status_on(&mut tx, &owner, &m.id).await?;
        tx.commit().await?;
        Ok(status)
    }
}
