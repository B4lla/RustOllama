//! Bounded offline metadata cache in a dedicated private, locked directory.
//! Append-only observations; no URL/token/redirect persistence. Caller UTC is
//! not trusted time. Staleness never grants download permission.
use super::{CatalogData, MAX_METADATA, Query, cache_etag, parse};
use crate::{Error, Result, digest, existing, private_dir, publish, regular, require_id};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const MAX_RECORD: u64 = 3 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    query: Query,
    etag: Option<String>,
    observed_ms: u64,
    body: String,
    body_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached {
    pub query: Query,
    pub etag: Option<String>,
    pub observed_ms: u64,
    pub fresh: bool,
    pub body: Vec<u8>,
    pub data: CatalogData,
    pub record_sha256: String,
}
pub struct CatalogCache {
    root: PathBuf,
    _lock: File,
}
impl CatalogCache {
    pub fn open(root: &Path) -> Result<Self> {
        private_dir(root)?;
        let root = root.canonicalize()?;
        let p = root.join("catalog-cache.lock");
        regular(&p)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lock = opts.open(p)?;
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                return Err(Error::Busy);
            }
            Err(e) => return Err(e.into()),
        }
        let cache = Self { root, _lock: lock };
        cache.entries()?;
        Ok(cache)
    }
    fn entries(&self) -> Result<Vec<(String, PathBuf, u64)>> {
        let mut out = Vec::new();
        let mut total = 0_u64;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let name = e.file_name().into_string().map_err(|_| Error::UnsafePath)?;
            if name == "catalog-cache.lock" {
                existing(&e.path())?;
                continue;
            }
            require_id(&name)?;
            let n = existing(&e.path())?.len();
            if n > MAX_RECORD || out.len() >= MAX_ENTRIES {
                return Err(Error::Limit);
            }
            total = total.checked_add(n).ok_or(Error::Limit)?;
            if total > MAX_CACHE_BYTES {
                return Err(Error::Limit);
            }
            out.push((name, e.path(), n));
        }
        Ok(out)
    }
    fn record(path: &Path, id: &str) -> Result<Record> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD || digest(&bytes) != id {
            return Err(Error::Integrity);
        }
        let r: Record = serde_json::from_slice(&bytes)?;
        if r.body.len() > MAX_METADATA
            || r.body_sha256 != digest(r.body.as_bytes())
            || r.etag.as_ref().is_some_and(|s| !cache_etag(s))
        {
            return Err(Error::Integrity);
        }
        parse(&r.query, r.body.as_bytes())?;
        Ok(r)
    }
    pub fn latest(&self, query: &Query, now_ms: u64, max_age_ms: u64) -> Result<Option<Cached>> {
        query.endpoint()?;
        let mut latest: Option<(String, Record)> = None;
        for (id, path, _) in self.entries()? {
            let r = Self::record(&path, &id)?;
            if &r.query != query {
                continue;
            }
            if let Some((_, old)) = &latest {
                if r.observed_ms == old.observed_ms && r != *old {
                    return Err(Error::Integrity);
                }
            }
            if latest
                .as_ref()
                .is_none_or(|(_, old)| r.observed_ms > old.observed_ms)
            {
                latest = Some((id, r));
            }
        }
        latest
            .map(|(id, r)| {
                let data = parse(&r.query, r.body.as_bytes())?;
                Ok(Cached {
                    query: r.query,
                    etag: r.etag,
                    observed_ms: r.observed_ms,
                    fresh: now_ms >= r.observed_ms && now_ms - r.observed_ms <= max_age_ms,
                    body: r.body.into_bytes(),
                    data,
                    record_sha256: id,
                })
            })
            .transpose()
    }
    /// Store only explicit, public metadata response bytes. No silent
    /// overwrite of observations; an identical retry is idempotent.
    pub fn store(&self, query: &Query, body: &[u8], etag: Option<&str>, at: u64) -> Result<Cached> {
        parse(query, body)?;
        if etag.is_some_and(|s| !cache_etag(s)) {
            return Err(Error::Protocol);
        }
        let r = Record {
            query: query.clone(),
            etag: etag.map(str::to_owned),
            observed_ms: at,
            body: String::from_utf8(body.to_vec()).map_err(|_| Error::Protocol)?,
            body_sha256: digest(body),
        };
        let bytes = serde_json::to_vec(&r)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(Error::Limit);
        }
        let id = digest(&bytes);
        if let Some(old) = self.latest(query, at, 0)? {
            if old.observed_ms > at || (old.observed_ms == at && old.record_sha256 != id) {
                return Err(Error::Stale);
            }
            if old.record_sha256 == id {
                return Ok(old);
            }
        }
        let entries = self.entries()?;
        let total = entries
            .iter()
            .try_fold(0_u64, |n, (_, _, v)| n.checked_add(*v).ok_or(Error::Limit))?;
        if entries.len() >= MAX_ENTRIES
            || total.checked_add(bytes.len() as u64).ok_or(Error::Limit)? > MAX_CACHE_BYTES
        {
            return Err(Error::Quota);
        }
        let mut temp = NamedTempFile::new_in(&self.root)?;
        temp.write_all(&bytes)?;
        publish(temp, &self.root.join(&id))?;
        self.latest(query, at, 0)?.ok_or(Error::Integrity)
    }
    /// Accept 304 only for the exact cached validator and prior observation.
    pub fn revalidated(
        &self,
        query: &Query,
        expected: &Cached,
        response_etag: Option<&str>,
        at: u64,
    ) -> Result<Cached> {
        let old = self.latest(query, at, 0)?.ok_or(Error::Missing)?;
        if old.record_sha256 != expected.record_sha256
            || old.etag.is_none()
            || response_etag.is_some_and(|s| Some(s) != old.etag.as_deref())
        {
            return Err(Error::Stale);
        }
        self.store(query, &old.body, old.etag.as_deref(), at)
    }
    /// Explicit removal of a single reviewed observation, never a model.
    pub fn discard(&self, record_sha256: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(Error::State);
        }
        require_id(record_sha256)?;
        let path = self.root.join(record_sha256);
        existing(&path)?;
        Self::record(&path, record_sha256)?;
        fs::remove_file(path)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
}
