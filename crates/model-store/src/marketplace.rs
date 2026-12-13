//! Offline model marketplace joined to immutable CAS manifests. No network,
//! download, runtime load, model execution or destructive GC. Host controls
//! private store ownership; catalog metadata is not evidence of compatibility.
use crate::{
    Manifest, Store,
    compatibility::{self, Capacity, Fit, Measurement, Profile},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
pub type Hash = [u8; 32];
const MAX_ENTRIES: usize = 2048;
const MAX_JSON: usize = 4 * 1024 * 1024;
const MAX_TAGS: usize = 16;
const MAX_TTL: u64 = 30 * 24 * 60 * 60 * 1000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Capacity,
    Stale,
    Denied,
    Missing,
    Duplicate,
    Expired,
    Parse,
    Store,
    Clock,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub model: String,
    pub version: String,
    pub variant: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Unknown,
    ClaimedYes,
    ClaimedNo,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub key: Key,
    pub publisher: String,
    pub license: String,
    pub architecture: String,
    pub quantization: String,
    pub file_type: Option<u32>,
    pub parameters: Option<u64>,
    pub bytes: u64,
    pub context: Option<u64>,
    pub vision: Capability,
    pub tools: Capability,
    pub blob_sha256: String,
    pub source_revision: String,
    pub homepage: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u16,
    entries: Vec<Entry>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    NotObserved,
    Available,
    LocalManifest { ids: Vec<String> },
    MetadataMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub entry: Entry,
    pub digest: Hash,
    pub favorite: bool,
    pub tags: Vec<String>,
    pub availability: Availability,
    pub expired: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub query: Option<String>,
    pub architecture: Option<String>,
    pub quantization: Option<String>,
    pub license: Option<String>,
    pub max_bytes: Option<u64>,
    pub min_context: Option<u64>,
    pub claimed_vision: bool,
    pub claimed_tools: bool,
    pub local_only: bool,
    pub favorites_only: bool,
    pub tag: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Cursor {
    owner: Hash,
    epoch: Hash,
    revision: u64,
    filter: Filter,
    after: Key,
}
pub struct Page {
    pub cards: Vec<Card>,
    pub next: Option<Cursor>,
    pub total: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Local {
    manifest: String,
    blob: String,
    bytes: u64,
    architecture: Option<String>,
    context: Option<u64>,
    file_type: Option<u32>,
    license: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    digest: Hash,
    favorite: bool,
    tags: Vec<String>,
}
pub struct Catalog {
    owner: Hash,
    epoch: Hash,
    revision: u64,
    observed: u64,
    expires: u64,
    entries: BTreeMap<Key, (Entry, Hash)>,
    local: Option<Vec<Local>>,
    marks: BTreeMap<Key, Mark>,
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn text(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
pub(super) fn url(s: &str) -> bool {
    if s.len() > 512 {
        return false;
    }
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let Some(tld) = host.rsplit('.').next() else {
        return false;
    };
    host.contains('.')
        && host.len() <= 253
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_lowercase())
        && !matches!(
            tld,
            "local"
                | "localhost"
                | "internal"
                | "test"
                | "invalid"
                | "onion"
                | "lan"
                | "home"
                | "arpa"
        )
        && host.split('.').all(|p| {
            !p.is_empty()
                && p.len() <= 63
                && !p.starts_with('-')
                && !p.ends_with('-')
                && !p.starts_with("xn--")
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~'))
        && !path.split('/').any(|p| p == "." || p == "..")
}
fn valid(e: &Entry) -> bool {
    label(&e.key.model)
        && label(&e.key.version)
        && label(&e.key.variant)
        && text(&e.publisher, 128)
        && text(&e.license, 128)
        && label(&e.architecture)
        && label(&e.quantization)
        && label(&e.source_revision)
        && crate::id_valid(&e.blob_sha256)
        && e.bytes > 0
        && e.context.is_none_or(|n| n > 0)
        && e.parameters.is_none_or(|n| n > 0)
        && e.homepage.as_deref().is_none_or(url)
}
pub fn encode(mut entries: Vec<Entry>) -> Result<Vec<u8>, Error> {
    if entries.len() > MAX_ENTRIES {
        return Err(Error::Capacity);
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    if entries.iter().any(|e| !valid(e)) {
        return Err(Error::Invalid);
    }
    if entries.windows(2).any(|w| w[0].key == w[1].key) {
        return Err(Error::Duplicate);
    }
    let bytes = serde_json::to_vec(&Wire {
        version: 1,
        entries,
    })
    .map_err(|_| Error::Parse)?;
    if bytes.len() > MAX_JSON {
        return Err(Error::Capacity);
    }
    Ok(bytes)
}
fn local_record(id: String, m: Manifest) -> Local {
    Local {
        manifest: id,
        blob: m.blob_sha256,
        bytes: m.bytes,
        architecture: m.metadata.architecture,
        context: m.metadata.context_length,
        file_type: m.metadata.file_type,
        license: m.metadata.license,
    }
}
fn matches(e: &Entry, m: &Local) -> bool {
    e.blob_sha256 == m.blob
        && e.bytes == m.bytes
        && m.architecture.as_deref() == Some(e.architecture.as_str())
        && e.context.is_none_or(|n| m.context == Some(n))
        && e.file_type.is_none_or(|n| m.file_type == Some(n))
        && m.license.as_deref().is_none_or(|s| s == e.license)
}
fn availability(e: &Entry, local: Option<&[Local]>) -> Availability {
    let Some(local) = local else {
        return Availability::NotObserved;
    };
    let ids: Vec<_> = local
        .iter()
        .filter(|m| matches(e, m))
        .map(|m| m.manifest.clone())
        .collect();
    if !ids.is_empty() {
        Availability::LocalManifest { ids }
    } else if local.iter().any(|m| m.blob == e.blob_sha256) {
        Availability::MetadataMismatch
    } else {
        Availability::Available
    }
}
fn validate_filter(f: &Filter) -> Result<(), Error> {
    if f.query
        .as_ref()
        .is_some_and(|s| s.len() > 128 || s.chars().any(char::is_control))
        || [&f.architecture, &f.quantization, &f.tag]
            .iter()
            .any(|s| s.as_ref().is_some_and(|v| !label(v)))
        || f.license.as_ref().is_some_and(|s| !text(s, 128))
        || f.min_context == Some(0)
        || f.max_bytes == Some(0)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn decode_entries(raw: &[u8], digest: Hash) -> Result<BTreeMap<Key, (Entry, Hash)>, Error> {
    if raw.len() > MAX_JSON {
        return Err(Error::Capacity);
    }
    if hash(raw) != digest {
        return Err(Error::Stale);
    }
    let w: Wire = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
    if w.version != 1 {
        return Err(Error::Invalid);
    }
    if w.entries.len() > MAX_ENTRIES {
        return Err(Error::Capacity);
    }
    let mut entries = BTreeMap::new();
    for e in w.entries {
        if !valid(&e) {
            return Err(Error::Invalid);
        }
        let d = hash(&serde_json::to_vec(&e).map_err(|_| Error::Parse)?);
        if entries.insert(e.key.clone(), (e, d)).is_some() {
            return Err(Error::Duplicate);
        }
    }
    Ok(entries)
}
/// Inert metadata inspection only. No local verification, acquisition,
/// favorites or runtime compatibility inferred from the cache.
pub fn inspect_cache(raw: &[u8], digest: Hash) -> Result<Vec<Entry>, Error> {
    Ok(decode_entries(raw, digest)?
        .into_values()
        .map(|(e, _)| e)
        .collect())
}
impl Catalog {
    /// Owner/epoch are host-issued opaque identity bindings, not secrets or
    /// permission tokens. This catalog must not share stores between owners.
    pub fn new(owner: Hash, epoch: Hash) -> Result<Self, Error> {
        if owner == [0; 32] || epoch == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner,
            epoch,
            revision: 0,
            observed: 0,
            expires: 0,
            entries: BTreeMap::new(),
            local: None,
            marks: BTreeMap::new(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
    fn check(&self, owner: Hash, expected: u64, now: u64) -> Result<(), Error> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        if expected != self.revision {
            return Err(Error::Stale);
        }
        if now < self.observed {
            return Err(Error::Clock);
        }
        Ok(())
    }
    fn bump(&mut self, now: u64) -> Result<u64, Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        self.observed = now;
        Ok(self.revision)
    }
    pub fn load(
        &mut self,
        owner: Hash,
        expected: u64,
        raw: &[u8],
        digest: Hash,
        now: u64,
        expires: u64,
    ) -> Result<u64, Error> {
        self.check(owner, expected, now)?;
        self.load_inner(owner, expected, raw, digest, now, now, expires)
    }
    pub fn restore_offline(
        &mut self,
        owner: Hash,
        expected: u64,
        raw: &[u8],
        digest: Hash,
        fetched: u64,
        expires: u64,
        now: u64,
    ) -> Result<u64, Error> {
        if fetched > now {
            return Err(Error::Clock);
        }
        self.load_inner(owner, expected, raw, digest, now, fetched, expires)
    }
    fn load_inner(
        &mut self,
        owner: Hash,
        expected: u64,
        raw: &[u8],
        digest: Hash,
        now: u64,
        fetched: u64,
        expires: u64,
    ) -> Result<u64, Error> {
        self.check(owner, expected, now)?;
        if raw.len() > MAX_JSON {
            return Err(Error::Capacity);
        }
        if hash(raw) != digest {
            return Err(Error::Stale);
        }
        if expires
            .checked_sub(fetched)
            .is_none_or(|n| n == 0 || n > MAX_TTL)
        {
            return Err(Error::Expired);
        }
        let entries = decode_entries(raw, digest)?;
        let rev = self.bump(now)?;
        self.marks
            .retain(|k, m| entries.get(k).is_some_and(|(_, d)| *d == m.digest));
        self.entries = entries;
        self.expires = expires;
        Ok(rev)
    }
    /// Merge separately reviewed upstream candidates without replacing
    /// curated entries or silently changing a previously observed version.
    /// Conservative global TTL: never extend existing catalog freshness
    /// using a partial observation. No grants, network or download.
    pub fn merge_upstream(
        &mut self,
        owner: Hash,
        expected: u64,
        candidates: &[crate::upstream::Candidate],
        now: u64,
        confirmed: bool,
    ) -> Result<u64, Error> {
        self.check(owner, expected, now)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        if candidates.is_empty() || candidates.len() > MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        let mut next = self.entries.clone();
        let mut seen = std::collections::BTreeSet::new();
        let mut expires = if self.entries.is_empty() {
            u64::MAX
        } else {
            self.expires
        };
        for c in candidates {
            let (e, ttl) = c.checked_entry(owner, now).map_err(|_| Error::Denied)?;
            if !valid(e) || !seen.insert(e.key.clone()) {
                return Err(Error::Invalid);
            }
            let digest = hash(&serde_json::to_vec(e).map_err(|_| Error::Parse)?);
            if next.get(&e.key).is_some_and(|(_, d)| *d != digest) {
                return Err(Error::Stale);
            }
            next.insert(e.key.clone(), (e.clone(), digest));
            expires = expires.min(ttl);
            if next.len() > MAX_ENTRIES {
                return Err(Error::Capacity);
            }
        }
        let rev = self.bump(now)?;
        self.entries = next;
        self.expires = expires;
        Ok(rev)
    }
    pub fn cache_bytes(&self, owner: Hash, expected: u64) -> Result<Vec<u8>, Error> {
        self.check(owner, expected, self.observed)?;
        encode(self.entries.values().map(|(e, _)| e.clone()).collect())
    }
    /// Read only bounded local manifests, not full blobs. On any failure
    /// discard the old inventory; do not report a stale installed state.
    /// No implicit scan on page/filter or catalog import.
    pub fn refresh_local(
        &mut self,
        owner: Hash,
        expected: u64,
        store: &Store,
        now: u64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<u64, Error> {
        self.check(owner, expected, now)?;
        let rev = self.bump(now)?;
        self.local = None;
        let ids = store.list(MAX_ENTRIES).map_err(|_| Error::Store)?;
        let mut items = Vec::new();
        for id in ids {
            if cancelled() {
                return Err(Error::Stale);
            }
            let m = store.inspect(&id).map_err(|_| Error::Store)?;
            items.push(local_record(id, m));
        }
        if cancelled() {
            return Err(Error::Stale);
        }
        self.local = Some(items);
        Ok(rev)
    }
    pub fn page(
        &mut self,
        owner: Hash,
        expected: u64,
        f: &Filter,
        cursor: Option<&Cursor>,
        limit: usize,
        now: u64,
    ) -> Result<Page, Error> {
        self.check(owner, expected, now)?;
        validate_filter(f)?;
        if !(1..=100).contains(&limit) {
            return Err(Error::Capacity);
        }
        if cursor.is_some_and(|c| {
            c.owner != owner || c.epoch != self.epoch || c.revision != expected || c.filter != *f
        }) {
            return Err(Error::Stale);
        }
        let q = f.query.as_deref().unwrap_or("").to_ascii_lowercase();
        let mut cards = Vec::new();
        let mut total = 0;
        let mut more = false;
        for (k, (e, d)) in &self.entries {
            let mark = self.marks.get(k);
            let favorite = mark.is_some_and(|m| m.favorite);
            if f.architecture
                .as_ref()
                .is_some_and(|v| v != &e.architecture)
                || f.quantization
                    .as_ref()
                    .is_some_and(|v| v != &e.quantization)
                || f.license.as_ref().is_some_and(|v| v != &e.license)
                || f.max_bytes.is_some_and(|v| e.bytes > v)
                || f.min_context
                    .is_some_and(|v| e.context.is_none_or(|n| n < v))
                || (f.claimed_vision && e.vision != Capability::ClaimedYes)
                || (f.claimed_tools && e.tools != Capability::ClaimedYes)
                || (f.favorites_only && !favorite)
                || f.tag
                    .as_ref()
                    .is_some_and(|v| !mark.is_some_and(|m| m.tags.contains(v)))
                || (!q.is_empty()
                    && ![&e.key.model, &e.publisher, &e.key.variant]
                        .iter()
                        .any(|s| s.to_ascii_lowercase().contains(&q)))
            {
                continue;
            }
            let state = availability(e, self.local.as_deref());
            if f.local_only && !matches!(state, Availability::LocalManifest { .. }) {
                continue;
            }
            total += 1;
            if cursor.is_some_and(|c| k <= &c.after) {
                continue;
            }
            if cards.len() == limit {
                more = true;
                continue;
            }
            cards.push(Card {
                entry: e.clone(),
                digest: *d,
                favorite,
                tags: mark.map_or_else(Vec::new, |m| m.tags.clone()),
                availability: state,
                expired: now >= self.expires,
            });
        }
        let next = if more {
            cards.last().map(|c| Cursor {
                owner,
                epoch: self.epoch,
                revision: expected,
                filter: f.clone(),
                after: c.entry.key.clone(),
            })
        } else {
            None
        };
        self.observed = now;
        Ok(Page { cards, next, total })
    }
    pub fn mark(
        &mut self,
        owner: Hash,
        expected: u64,
        key: &Key,
        digest: Hash,
        favorite: bool,
        mut tags: Vec<String>,
        now: u64,
    ) -> Result<u64, Error> {
        self.check(owner, expected, now)?;
        let (_, d) = self.entries.get(key).ok_or(Error::Missing)?;
        if *d != digest {
            return Err(Error::Stale);
        }
        if tags.len() > MAX_TAGS || tags.iter().any(|v| !crate::tag_valid(v)) {
            return Err(Error::Invalid);
        }
        tags.sort();
        if tags.windows(2).any(|w| w[0] == w[1]) {
            return Err(Error::Duplicate);
        }
        let rev = self.bump(now)?;
        if !favorite && tags.is_empty() {
            self.marks.remove(key);
        } else {
            self.marks.insert(
                key.clone(),
                Mark {
                    digest,
                    favorite,
                    tags,
                },
            );
        }
        Ok(rev)
    }
    /// Persist only local UI marks, bound to owner and exact catalog entry.
    /// No local blob observations or proof of trust are serialized.
    pub fn marks_bytes(&self, owner: Hash, expected: u64) -> Result<Vec<u8>, Error> {
        self.check(owner, expected, self.observed)?;
        let entries = self
            .marks
            .iter()
            .map(|(key, m)| SavedMark {
                key: key.clone(),
                digest: m.digest,
                favorite: m.favorite,
                tags: m.tags.clone(),
            })
            .collect();
        let raw = serde_json::to_vec(&SavedMarks {
            version: 1,
            owner,
            entries,
        })
        .map_err(|_| Error::Parse)?;
        if raw.len() > MAX_JSON {
            return Err(Error::Capacity);
        }
        Ok(raw)
    }
    pub fn restore_marks(
        &mut self,
        owner: Hash,
        expected: u64,
        raw: &[u8],
        digest: Hash,
        now: u64,
    ) -> Result<(u64, usize), Error> {
        self.check(owner, expected, now)?;
        if raw.len() > MAX_JSON {
            return Err(Error::Capacity);
        }
        if hash(raw) != digest {
            return Err(Error::Stale);
        }
        let w: SavedMarks = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if w.owner != owner {
            return Err(Error::Denied);
        }
        if w.version != 1 || w.entries.len() > MAX_ENTRIES {
            return Err(Error::Invalid);
        }
        let mut marks = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut ignored = 0;
        for mut m in w.entries {
            if !seen.insert(m.key.clone()) {
                return Err(Error::Duplicate);
            }
            if !label(&m.key.model)
                || !label(&m.key.version)
                || !label(&m.key.variant)
                || m.digest == [0; 32]
                || m.tags.len() > MAX_TAGS
                || m.tags.iter().any(|t| !crate::tag_valid(t))
            {
                return Err(Error::Invalid);
            }
            m.tags.sort();
            if m.tags.windows(2).any(|w| w[0] == w[1]) {
                return Err(Error::Duplicate);
            }
            if self.entries.get(&m.key).is_none_or(|(_, d)| *d != m.digest) {
                ignored += 1;
                continue;
            }
            if m.favorite || !m.tags.is_empty() {
                marks.insert(
                    m.key,
                    Mark {
                        digest: m.digest,
                        favorite: m.favorite,
                        tags: m.tags,
                    },
                );
            }
        }
        let rev = self.bump(now)?;
        self.marks = marks;
        Ok((rev, ignored))
    }
    /// Convert a fresh, explicitly reviewed immutable artifact into the
    /// existing F03 acquisition spec. The strong ETag must be observed on
    /// the artifact itself by the trusted transport, not metadata ETag.
    /// No HTTP effect, queue admission, credential or execution authority.
    pub fn reviewed_acquisition(
        &self,
        owner: Hash,
        expected: u64,
        review: crate::upstream::DownloadReview,
        confirmed: Hash,
        artifact_etag: &str,
        now: u64,
        host_authorized: bool,
    ) -> Result<ReviewedAcquisition, Error> {
        self.check(owner, expected, now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        if now >= self.expires {
            return Err(Error::Expired);
        }
        let (entry, origin, provenance, expires) = review
            .consume(owner, confirmed, now)
            .map_err(|_| Error::Denied)?;
        let (live, digest) = self.entries.get(&entry.key).ok_or(Error::Missing)?;
        if live != &entry {
            return Err(Error::Stale);
        }
        let source = if origin.starts_with("https://huggingface.co/") {
            crate::acquisition::Source::HuggingFace
        } else if origin.starts_with("https://registry.ollama.ai/") {
            crate::acquisition::Source::Ollama
        } else {
            return Err(Error::Denied);
        };
        let spec = crate::acquisition::Spec {
            source,
            origin: format!("f17:{:x}", Sha256::digest(origin.as_bytes())),
            sha256: entry.blob_sha256,
            bytes: entry.bytes,
            etag: artifact_etag.to_owned(),
        };
        spec.validate().map_err(|_| Error::Invalid)?;
        Ok(ReviewedAcquisition {
            owner,
            epoch: self.epoch,
            revision: expected,
            key: entry.key,
            digest: *digest,
            issued: now,
            expires: expires.min(self.expires),
            origin,
            provenance,
            spec,
        })
    }

    /// Explicit local verification of exact candidate manifest+blob. Full
    /// hashing is expensive and never invoked by browse. Caller must hold
    /// store lease and respect cancellation at scheduling layer.
    pub fn verify_local(
        &mut self,
        owner: Hash,
        expected: u64,
        key: &Key,
        manifest: &str,
        store: &Store,
        now: u64,
    ) -> Result<Verified, Error> {
        self.check(owner, expected, now)?;
        let (e, d) = self.entries.get(key).ok_or(Error::Missing)?;
        if !matches!(availability(e,self.local.as_deref()),Availability::LocalManifest{ids} if ids.iter().any(|i|i==manifest))
        {
            return Err(Error::Missing);
        }
        let m = store.verify(manifest).map_err(|_| Error::Store)?;
        let local = local_record(manifest.to_owned(), m);
        if !matches(e, &local) {
            return Err(Error::Stale);
        }
        let verified = Verified {
            owner,
            epoch: self.epoch,
            revision: expected,
            key: key.clone(),
            digest: *d,
            manifest: manifest.to_owned(),
            context: local.context,
        };
        self.observed = now;
        Ok(verified)
    }
    /// Fit is conditional on exact measured profile, not catalog claims
    /// or bytes on disk. No reservation or loading side effect.
    pub fn fit(
        &self,
        owner: Hash,
        expected: u64,
        v: &Verified,
        profile: Profile,
        measurement: Option<Measurement>,
        capacity: Option<Capacity>,
    ) -> Result<Fit, Error> {
        self.check(owner, expected, self.observed)?;
        if v.owner != owner
            || v.epoch != self.epoch
            || v.revision != expected
            || self.entries.get(&v.key).is_none_or(|(_, d)| *d != v.digest)
        {
            return Err(Error::Stale);
        }
        let actual = hex(profile.manifest_sha256);
        if actual != v.manifest {
            return Ok(Fit::Unknown);
        }
        Ok(compatibility::assess(
            profile,
            v.context,
            measurement,
            capacity,
        ))
    }
}
fn hex(d: Hash) -> String {
    d.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
pub struct Verified {
    owner: Hash,
    epoch: Hash,
    revision: u64,
    key: Key,
    digest: Hash,
    manifest: String,
    context: Option<u64>,
}
impl Verified {
    pub fn manifest(&self) -> &str {
        &self.manifest
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedMarks {
    version: u16,
    owner: Hash,
    entries: Vec<SavedMark>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedMark {
    key: Key,
    digest: Hash,
    favorite: bool,
    tags: Vec<String>,
}

/// Exact local acquisition candidate. Not a grant and not serializable.
/// Revalidate the live catalog before every transport or publication step.
pub struct ReviewedAcquisition {
    owner: Hash,
    epoch: Hash,
    revision: u64,
    key: Key,
    digest: Hash,
    issued: u64,
    expires: u64,
    origin: String,
    provenance: Hash,
    spec: crate::acquisition::Spec,
}
impl ReviewedAcquisition {
    pub fn live<'a>(
        &'a self,
        catalog: &Catalog,
        owner: Hash,
        now: u64,
    ) -> Result<(&'a crate::acquisition::Spec, &'a str, Hash), Error> {
        catalog.check(owner, self.revision, now)?;
        if owner != self.owner || catalog.epoch != self.epoch {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires || now >= catalog.expires {
            return Err(Error::Expired);
        }
        let (_, digest) = catalog.entries.get(&self.key).ok_or(Error::Missing)?;
        if digest != &self.digest {
            return Err(Error::Stale);
        }
        Ok((&self.spec, &self.origin, self.provenance))
    }
}
