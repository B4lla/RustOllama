//! Bounded inspection of an initialized cooperative CAS, without writes.
use super::{
    Error, Manifest, Result, SCHEMA, digest, existing, private_dir, read_record, require_id,
};
use fs2::FileExt;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
};

pub const MAX_MANIFESTS: usize = 128;
pub const MAX_BLOBS: usize = 512;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobObservation {
    SizeMatches,
    Missing,
    SizeMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub manifest_sha256: String,
    pub declared_bytes: u64,
    pub blob: BlobObservation,
    pub gguf_version: u32,
    pub tensors: u64,
    pub context_length: Option<u64>,
    pub file_type: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub entries: Vec<Entry>,
    pub committed_blob_bytes: u64,
    pub blob_count: usize,
}

fn check(progress: &mut impl FnMut() -> bool) -> Result<()> {
    if progress() {
        Ok(())
    } else {
        Err(Error::Cancelled)
    }
}
/// Requires a trusted explicit directory and the existing cooperating lock.
/// Checks manifest hashes, not blob hashes or runtime compatibility.
/// Hostile/noncooperative filesystem mutation is outside this lab boundary.
pub fn inspect(root: &Path, mut progress: impl FnMut() -> bool) -> Result<Inventory> {
    check(&mut progress)?;
    if !root.is_absolute() {
        return Err(Error::UnsafePath);
    }
    private_dir(root)?;
    let root = root.canonicalize()?;
    let lock_path = root.join("model-store.lock");
    let _ = existing(&lock_path)?;
    let lock = File::open(lock_path)?;
    match FileExt::try_lock_shared(&lock) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            return Err(Error::Busy);
        }
        Err(e) => return Err(e.into()),
    }
    for name in ["blobs", "manifests", "tags", "staging"] {
        check(&mut progress)?;
        private_dir(&root.join(name))?;
    }
    let mut blobs = BTreeMap::new();
    let mut total = 0u64;
    for item in fs::read_dir(root.join("blobs"))? {
        check(&mut progress)?;
        if blobs.len() >= MAX_BLOBS {
            return Err(Error::Limit);
        }
        let item = item?;
        let id = item
            .file_name()
            .into_string()
            .map_err(|_| Error::InvalidId)?;
        require_id(&id)?;
        let bytes = existing(&item.path())?.len();
        total = total.checked_add(bytes).ok_or(Error::Limit)?;
        if blobs.insert(id, bytes).is_some() {
            return Err(Error::Integrity);
        }
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(root.join("manifests"))? {
        check(&mut progress)?;
        if entries.len() >= MAX_MANIFESTS {
            return Err(Error::Limit);
        }
        let item = item?;
        let id = item
            .file_name()
            .into_string()
            .map_err(|_| Error::InvalidId)?;
        require_id(&id)?;
        let bytes = read_record(&item.path())?;
        if digest(&bytes) != id {
            return Err(Error::Integrity);
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if manifest.schema != SCHEMA {
            return Err(Error::Schema);
        }
        require_id(&manifest.blob_sha256)?;
        let blob = match blobs.get(&manifest.blob_sha256) {
            Some(&size) if size == manifest.bytes => BlobObservation::SizeMatches,
            Some(_) => BlobObservation::SizeMismatch,
            None => BlobObservation::Missing,
        };
        entries.push(Entry {
            manifest_sha256: id,
            declared_bytes: manifest.bytes,
            blob,
            gguf_version: manifest.metadata.version,
            tensors: manifest.metadata.tensors,
            context_length: manifest.metadata.context_length,
            file_type: manifest.metadata.file_type,
        });
    }
    entries.sort_unstable_by(|a, b| a.manifest_sha256.cmp(&b.manifest_sha256));
    check(&mut progress)?;
    drop(lock);
    Ok(Inventory {
        entries,
        committed_blob_bytes: total,
        blob_count: blobs.len(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use ai_gguf_format::Metadata;
    use std::io;
    fn private() -> io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(dir)
    }
    fn put(root: &Path, blob: &str, size: u64) -> Result<String> {
        let manifest = Manifest {
            schema: SCHEMA,
            blob_sha256: blob.into(),
            bytes: size,
            metadata: Metadata {
                version: 3,
                tensors: 7,
                entries: 0,
                name: None,
                architecture: None,
                license: None,
                file_type: Some(15),
                context_length: Some(4096),
            },
            source: Some("private-source".into()),
            matched_expected_checksum: false,
        };
        let raw = serde_json::to_vec(&manifest)?;
        let id = digest(&raw);
        fs::write(root.join("manifests").join(&id), raw)?;
        Ok(id)
    }
    #[test]
    fn missing_store_never_initialized() -> Result<()> {
        let dir = private()?;
        assert!(inspect(dir.path(), || true).is_err());
        assert!(matches!(
            inspect(dir.path(), || false),
            Err(Error::Cancelled)
        ));
        assert!(fs::read_dir(dir.path())?.next().is_none());
        Ok(())
    }
    #[test]
    fn observes_distinct_blob_states_without_content_or_source() -> Result<()> {
        let dir = private()?;
        drop(Store::open(dir.path())?);
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        fs::write(dir.path().join("blobs").join(&a), b"abc")?;
        fs::write(dir.path().join("blobs").join(&b), b"x")?;
        let first = put(dir.path(), &a, 3)?;
        let second = put(dir.path(), &b, 3)?;
        let third = put(dir.path(), &c, 3)?;
        let result = inspect(dir.path(), || true)?;
        assert_eq!(result.committed_blob_bytes, 4);
        assert_eq!(result.blob_count, 2);
        for (id, status) in [
            (first, BlobObservation::SizeMatches),
            (second, BlobObservation::SizeMismatch),
            (third, BlobObservation::Missing),
        ] {
            assert_eq!(
                result
                    .entries
                    .iter()
                    .find(|e| e.manifest_sha256 == id)
                    .map(|e| e.blob),
                Some(status)
            );
        }
        assert!(!format!("{result:?}").contains("private-source"));
        Ok(())
    }
    #[test]
    fn exact_blob_verification_can_cancel_and_does_not_change_store() -> Result<()> {
        let dir = private()?;
        let store = Store::open(dir.path())?;
        let body = vec![42u8; 131_072];
        let blob = digest(&body);
        let path = dir.path().join("blobs").join(&blob);
        fs::write(&path, &body)?;
        let id = put(dir.path(), &blob, body.len() as u64)?;
        assert!(matches!(
            store.verify_bounded_with_progress(&id, 1, |_| true),
            Err(Error::Limit)
        ));
        assert!(matches!(
            store.verify_bounded_with_progress(&id, body.len() as u64, |n| n < 65_536),
            Err(Error::Cancelled)
        ));
        assert_eq!(
            store
                .verify_bounded_with_progress(&id, body.len() as u64, |_| true)?
                .bytes,
            body.len() as u64
        );
        fs::write(&path, vec![43u8; body.len()])?;
        assert!(matches!(
            store.verify_bounded_with_progress(&id, body.len() as u64, |_| true),
            Err(Error::Integrity)
        ));
        drop(store);
        drop(Store::open_existing(dir.path())?);
        Ok(())
    }
    #[test]
    fn exclusive_writer_and_corruption_rejected() -> Result<()> {
        let dir = private()?;
        let writer = Store::open(dir.path())?;
        assert!(matches!(inspect(dir.path(), || true), Err(Error::Busy)));
        drop(writer);
        fs::write(
            dir.path().join("manifests").join("a".repeat(64)),
            b"wrong hash",
        )?;
        assert!(matches!(
            inspect(dir.path(), || true),
            Err(Error::Integrity)
        ));
        Ok(())
    }
    #[test]
    fn cancellation_releases_lock() -> Result<()> {
        let dir = private()?;
        drop(Store::open(dir.path())?);
        let mut steps = 0;
        assert!(matches!(
            inspect(dir.path(), || {
                steps += 1;
                steps < 3
            }),
            Err(Error::Cancelled)
        ));
        drop(Store::open(dir.path())?);
        Ok(())
    }
    #[test]
    fn bounded_scan() -> Result<()> {
        let dir = private()?;
        drop(Store::open(dir.path())?);
        for i in 0..=MAX_BLOBS {
            fs::write(dir.path().join("blobs").join(format!("{i:064x}")), b"")?;
        }
        assert!(matches!(inspect(dir.path(), || true), Err(Error::Limit)));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_blob() -> Result<()> {
        let dir = private()?;
        drop(Store::open(dir.path())?);
        let target = dir.path().join("target");
        fs::write(&target, b"not a blob")?;
        std::os::unix::fs::symlink(&target, dir.path().join("blobs").join("a".repeat(64)))?;
        assert!(matches!(
            inspect(dir.path(), || true),
            Err(Error::UnsafePath)
        ));
        Ok(())
    }
}
