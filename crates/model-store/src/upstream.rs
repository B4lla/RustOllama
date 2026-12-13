//! D29: bounded public metadata adapters. No scraping, private repositories,
//! credentials, automatic paging, downloads, or execution. Registry records
//! are claims, not publisher authentication or runtime compatibility.
use crate::marketplace::{self, Capability, Entry, Key};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
pub type Hash = [u8; 32];
pub const CAP: usize = 512 * 1024;
const MAX_TTL: u64 = 24 * 60 * 60 * 1000;
const MAX_FILES: usize = 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Capacity,
    Stale,
    Expired,
    Parse,
    Unsupported,
}
type Result<T> = std::result::Result<T, Error>;
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn hex(h: Hash) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn repo(s: &str) -> bool {
    s.split_once('/').is_some_and(|(a, b)| part(a) && part(b))
}
fn commit(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn etag(s: &str) -> bool {
    let s = s.strip_prefix("W/").unwrap_or(s);
    s.len() >= 2
        && s.len() <= 256
        && s.starts_with('"')
        && s.ends_with('"')
        && s[1..s.len() - 1]
            .bytes()
            .all(|b| b == 33 || (35..=126).contains(&b))
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Query {
    HfSearch(String),
    HfRevision {
        repo: String,
        revision: String,
    },
    OllamaManifest {
        namespace: String,
        model: String,
        tag: String,
    },
}
impl Query {
    fn url(&self) -> Result<String> {
        match self {
            Self::HfSearch(q)
                if (3..=64).contains(&q.len())
                    && q.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
            {
                Ok(format!(
                    "https://huggingface.co/api/models?search={q}&filter=gguf&limit=50"
                ))
            }
            Self::HfRevision { repo: r, revision } if repo(r) && commit(revision) => Ok(format!(
                "https://huggingface.co/api/models/{r}/revision/{revision}?blobs=true"
            )),
            Self::OllamaManifest {
                namespace,
                model,
                tag,
            } if part(namespace) && part(model) && part(tag) => Ok(format!(
                "https://registry.ollama.ai/v2/{namespace}/{model}/manifests/{tag}"
            )),
            _ => Err(Error::Invalid),
        }
    }
}
/// Raw ETag and URL are trusted-adapter-only. Snapshot contains projection,
/// not arbitrary remote JSON, templates, card text, config or credentials.
pub struct Plan {
    owner: Hash,
    query: Query,
    url: String,
    issued: u64,
    expires: u64,
    prior: Option<Hash>,
    etag: Option<String>,
    fingerprint: Hash,
}
impl Plan {
    pub fn new(
        owner: Hash,
        query: Query,
        now: u64,
        expires: u64,
        prior: Option<&Snapshot>,
        confirmed: bool,
    ) -> Result<Self> {
        if !confirmed || owner == [0; 32] {
            return Err(Error::Denied);
        }
        if now == 0
            || expires
                .checked_sub(now)
                .is_none_or(|d| d == 0 || d > MAX_TTL)
        {
            return Err(Error::Expired);
        }
        let url = query.url()?;
        if prior.is_some_and(|p| p.owner != owner || p.query != query || now < p.fetched) {
            return Err(Error::Stale);
        }
        let mut h = Sha256::new();
        h.update(b"f17-upstream-metadata-v1");
        h.update(owner);
        field(&mut h, url.as_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        let prior_hash = prior.map(|p| p.fingerprint);
        let tag = prior.and_then(|p| p.etag.clone());
        if let Some(d) = prior_hash {
            h.update([1]);
            h.update(d);
        } else {
            h.update([0]);
        }
        if let Some(e) = &tag {
            field(&mut h, e.as_bytes());
        }
        Ok(Self {
            owner,
            query,
            url,
            issued: now,
            expires,
            prior: prior_hash,
            etag: tag,
            fingerprint: h.finalize().into(),
        })
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn owner(&self) -> Hash {
        self.owner
    }
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn live(&self, owner: Hash, now: u64) -> Result<()> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    #[cfg(feature = "download-http-lab")]
    pub(crate) fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }
    #[cfg(feature = "download-http-lab")]
    pub(crate) fn accept_header(&self) -> &'static str {
        match &self.query {
            Query::OllamaManifest { .. } => {
                "application/vnd.docker.distribution.manifest.v2+json, application/json"
            }
            _ => "application/json",
        }
    }
    /// Fixture/host handoff. Transport adapter calls this with observed
    /// status and ETag. 304 requires matching prior and empty response.
    pub fn accept(
        self,
        status: u16,
        header: Option<&str>,
        raw: &[u8],
        prior: Option<&Snapshot>,
        now: u64,
        verified_transport: bool,
    ) -> Result<Snapshot> {
        if !verified_transport {
            return Err(Error::Denied);
        }
        self.live(self.owner, now)?;
        if header.is_some_and(|v| !etag(v)) || raw.len() > CAP {
            return Err(Error::Invalid);
        }
        let (payload, source, tag) = match status {
            200 => (
                parse(&self.query, raw)?,
                hash(raw),
                header.map(str::to_owned),
            ),
            304 => {
                let p = prior.ok_or(Error::Stale)?;
                if !raw.is_empty()
                    || self.prior != Some(p.fingerprint)
                    || self.etag.is_none()
                    || p.owner != self.owner
                    || p.query != self.query
                    || header.is_some_and(|x| Some(x) != self.etag.as_deref())
                {
                    return Err(Error::Stale);
                }
                (p.payload.clone(), p.source, self.etag.clone())
            }
            _ => return Err(Error::Unsupported),
        };
        let mut h = Sha256::new();
        h.update(b"f17-upstream-snapshot-v1");
        h.update(self.fingerprint);
        h.update(source);
        h.update(now.to_le_bytes());
        if let Some(e) = &tag {
            field(&mut h, e.as_bytes());
        }
        Ok(Snapshot {
            owner: self.owner,
            query: self.query,
            fetched: now,
            expires: self.expires,
            etag: tag,
            source,
            payload,
            fingerprint: h.finalize().into(),
            online: true,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    pub id: String,
    pub revision: Option<String>,
    pub gated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub name: String,
    pub digest: String,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Payload {
    Search(Vec<Repo>),
    Hf {
        repo: String,
        revision: String,
        artifacts: Vec<Artifact>,
        license: Option<String>,
    },
    Ollama {
        namespace: String,
        model: String,
        tag: String,
        manifest: Hash,
        artifacts: Vec<Artifact>,
        standalone_candidate: bool,
    },
}
pub struct Snapshot {
    owner: Hash,
    query: Query,
    fetched: u64,
    expires: u64,
    etag: Option<String>,
    source: Hash,
    payload: Payload,
    fingerprint: Hash,
    online: bool,
}
impl Snapshot {
    pub fn payload(&self) -> &Payload {
        &self.payload
    }
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn expired(&self, now: u64) -> bool {
        now < self.fetched || now >= self.expires
    }
    pub fn source_digest(&self) -> Hash {
        self.source
    }
    pub fn online_observed(&self) -> bool {
        self.online
    }
    /// Cache only the bounded projection and ETag, not raw server bodies.
    /// Caller stores owner-bound digest and times in the existing cache.
    pub fn cache_bytes(&self, owner: Hash) -> Result<Vec<u8>> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        let raw = serde_json::to_vec(&Cache {
            version: 1,
            owner: self.owner,
            query: self.query.clone(),
            fetched: self.fetched,
            expires: self.expires,
            etag: self.etag.clone(),
            source: self.source,
            payload: self.payload.clone(),
            fingerprint: self.fingerprint,
        })
        .map_err(|_| Error::Parse)?;
        if raw.len() > CAP {
            return Err(Error::Capacity);
        }
        Ok(raw)
    }
    /// Offline cache can be browsed and used for conditional revalidation,
    /// never directly promoted. Digest is trusted storage evidence, not
    /// signature/authentication. A fresh 304 binds to this exact record.
    pub fn restore(owner: Hash, raw: &[u8], expected: Hash, now: u64) -> Result<Self> {
        if raw.is_empty() || raw.len() > CAP {
            return Err(Error::Capacity);
        }
        if hash(raw) != expected {
            return Err(Error::Stale);
        }
        let c: Cache = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if c.version != 1
            || c.owner != owner
            || owner == [0; 32]
            || c.source == [0; 32]
            || c.fingerprint == [0; 32]
            || c.fetched == 0
            || c.fetched > now
            || c.expires
                .checked_sub(c.fetched)
                .is_none_or(|d| d == 0 || d > MAX_TTL)
            || c.etag.as_ref().is_some_and(|s| !etag(s))
        {
            return Err(Error::Invalid);
        }
        c.query.url()?;
        validate_projection(&c.query, &c.payload)?;
        if serde_json::to_vec(&c).map_err(|_| Error::Parse)? != raw {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner,
            query: c.query,
            fetched: c.fetched,
            expires: c.expires,
            etag: c.etag,
            source: c.source,
            payload: c.payload,
            fingerprint: c.fingerprint,
            online: false,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cache {
    version: u16,
    owner: Hash,
    query: Query,
    fetched: u64,
    expires: u64,
    etag: Option<String>,
    source: Hash,
    payload: Payload,
    fingerprint: Hash,
}
fn validate_projection(q: &Query, p: &Payload) -> Result<()> {
    let valid_artifacts = |a: &[Artifact]| -> bool {
        a.len() <= MAX_FILES
            && a.iter()
                .all(|x| part(&x.name) && crate::id_valid(&x.digest) && x.bytes > 0)
            && a.iter().map(|x| &x.name).collect::<BTreeSet<_>>().len() == a.len()
    };
    let valid = match (q, p) {
        (Query::HfSearch(_), Payload::Search(rows)) => {
            rows.len() <= 50
                && rows
                    .iter()
                    .all(|r| repo(&r.id) && r.revision.as_ref().is_none_or(|s| commit(s)))
                && rows.iter().map(|r| &r.id).collect::<BTreeSet<_>>().len() == rows.len()
        }
        (
            Query::HfRevision {
                repo: r,
                revision: v,
            },
            Payload::Hf {
                repo,
                revision,
                artifacts,
                license,
            },
        ) => {
            r == repo
                && v == revision
                && valid_artifacts(artifacts)
                && artifacts.iter().all(|a| a.name.ends_with(".gguf"))
                && license.as_ref().is_none_or(|s| part(s))
        }
        (
            Query::OllamaManifest {
                namespace: n,
                model: m,
                tag: t,
            },
            Payload::Ollama {
                namespace,
                model,
                tag,
                manifest,
                artifacts,
                standalone_candidate,
            },
        ) => {
            n == namespace
                && m == model
                && t == tag
                && *manifest != [0; 32]
                && artifacts.len() <= 64
                && valid_artifacts(artifacts)
                && artifacts.iter().all(|a| a.name == a.digest)
                && (!standalone_candidate || artifacts.len() == 1)
        }
        _ => false,
    };
    if !valid {
        return Err(Error::Invalid);
    }
    Ok(())
}
#[derive(Deserialize)]
struct HfRepo {
    id: String,
    sha: Option<String>,
    private: Option<bool>,
    gated: Option<serde_json::Value>,
    disabled: Option<bool>,
}
fn public(p: Option<bool>, g: Option<&serde_json::Value>, disabled: Option<bool>) -> bool {
    p == Some(false) && matches!(g, Some(serde_json::Value::Bool(false))) && disabled != Some(true)
}
#[derive(Deserialize)]
struct HfInfo {
    id: String,
    sha: String,
    private: bool,
    gated: serde_json::Value,
    disabled: Option<bool>,
    siblings: Vec<Sibling>,
    #[serde(rename = "cardData")]
    card: Option<Card>,
}
#[derive(Deserialize)]
struct Card {
    license: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct Sibling {
    rfilename: String,
    size: Option<u64>,
    lfs: Option<Lfs>,
}
#[derive(Deserialize)]
struct Lfs {
    sha256: String,
    size: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ollama {
    schema_version: u32,
    media_type: String,
    config: Layer,
    layers: Vec<Layer>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layer {
    media_type: String,
    digest: String,
    size: u64,
}
fn layer(l: &Layer) -> Result<String> {
    let d = l.digest.strip_prefix("sha256:").ok_or(Error::Invalid)?;
    if !crate::id_valid(d) || l.size == 0 || l.media_type.len() > 128 {
        return Err(Error::Invalid);
    }
    Ok(d.to_owned())
}
fn parse(q: &Query, raw: &[u8]) -> Result<Payload> {
    if raw.is_empty() || raw.len() > CAP {
        return Err(Error::Capacity);
    }
    match q {
        Query::HfSearch(_) => {
            let rows: Vec<HfRepo> = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
            if rows.len() > 50 {
                return Err(Error::Capacity);
            }
            let mut ids = BTreeSet::new();
            let mut result = Vec::new();
            for r in rows {
                if !repo(&r.id)
                    || !ids.insert(r.id.clone())
                    || r.sha.as_ref().is_some_and(|s| !commit(s))
                {
                    return Err(Error::Invalid);
                }
                if r.private == Some(true) || r.disabled == Some(true) {
                    continue;
                }
                let gated = !public(r.private, r.gated.as_ref(), r.disabled);
                result.push(Repo {
                    id: r.id,
                    revision: r.sha,
                    gated,
                });
            }
            Ok(Payload::Search(result))
        }
        Query::HfRevision { repo: r, revision } => {
            let m: HfInfo = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
            if &m.id != r
                || &m.sha != revision
                || !public(Some(m.private), Some(&m.gated), m.disabled)
            {
                return Err(Error::Denied);
            }
            if m.siblings.len() > MAX_FILES {
                return Err(Error::Capacity);
            }
            let mut seen = BTreeSet::new();
            let mut artifacts = Vec::new();
            for s in m.siblings {
                if s.rfilename.len() > 512 || !seen.insert(s.rfilename.clone()) {
                    return Err(Error::Invalid);
                }
                // Only flat, single-file GGUF candidates. No shards, nested
                // paths or mmproj by inference. Host reviews single-file claim.
                if !part(&s.rfilename) || !s.rfilename.ends_with(".gguf") {
                    continue;
                }
                let Some(l) = s.lfs else {
                    continue;
                };
                if !crate::id_valid(&l.sha256) || l.size == 0 || s.size != Some(l.size) {
                    return Err(Error::Invalid);
                }
                artifacts.push(Artifact {
                    name: s.rfilename,
                    digest: l.sha256,
                    bytes: l.size,
                });
            }
            let license = m
                .card
                .and_then(|c| c.license)
                .and_then(|v| v.as_str().filter(|s| part(s)).map(str::to_owned));
            Ok(Payload::Hf {
                repo: r.clone(),
                revision: revision.clone(),
                artifacts,
                license,
            })
        }
        Query::OllamaManifest {
            namespace,
            model,
            tag,
        } => {
            let m: Ollama = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
            if m.schema_version != 2
                || m.media_type != "application/vnd.docker.distribution.manifest.v2+json"
                || m.layers.is_empty()
                || m.layers.len() > 64
            {
                return Err(Error::Unsupported);
            }
            layer(&m.config)?;
            let mut ids = BTreeSet::new();
            let mut artifacts = Vec::new();
            let mut extra = false;
            for l in m.layers {
                let d = layer(&l)?;
                if !ids.insert(d.clone()) {
                    return Err(Error::Invalid);
                }
                if l.media_type == "application/vnd.ollama.image.model" {
                    artifacts.push(Artifact {
                        name: d.clone(),
                        digest: d,
                        bytes: l.size,
                    });
                } else if l.media_type != "application/vnd.ollama.image.license" {
                    extra = true;
                }
            }
            // Conservative: template, adapter, projector, params or unknown
            // layer makes a standalone candidate ineligible for promotion.
            let standalone_candidate = artifacts.len() == 1 && !extra;
            Ok(Payload::Ollama {
                namespace: namespace.clone(),
                model: model.clone(),
                tag: tag.clone(),
                manifest: hash(raw),
                artifacts,
                standalone_candidate,
            })
        }
    }
}
/// Host-reviewed claims for a particular candidate. No guessing architecture,
/// quantization or license from name. Evidence is not cryptographic proof.
pub struct Review {
    pub snapshot: Hash,
    pub artifact: String,
    pub publisher: String,
    pub license: String,
    pub architecture: String,
    pub quantization: String,
    pub provenance: Hash,
    pub standalone_verified: bool,
}
pub struct Candidate {
    entry: Entry,
    source: Hash,
    provenance: Hash,
    owner: Hash,
    expires: u64,
    issued: u64,
    origin: String,
}
impl Candidate {
    pub fn entry(&self) -> &Entry {
        &self.entry
    }
    pub fn source_digest(&self) -> Hash {
        self.source
    }
    pub fn provenance(&self) -> Hash {
        self.provenance
    }
    pub(crate) fn checked_entry(&self, owner: Hash, now: u64) -> Result<(&Entry, u64)> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok((&self.entry, self.expires))
    }
    /// Promote as a single reviewed local catalog record. Does not grant
    /// download; host merges with current catalog using its revision CAS.
    pub fn catalog_bytes(&self, owner: Hash, now: u64) -> Result<Vec<u8>> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        marketplace::encode(vec![self.entry.clone()]).map_err(|_| Error::Invalid)
    }
}
impl Snapshot {
    pub fn review(&self, owner: Hash, r: Review, now: u64, confirmed: bool) -> Result<Candidate> {
        if !confirmed || !r.standalone_verified || owner != self.owner || r.provenance == [0; 32] {
            return Err(Error::Denied);
        }
        if !self.online {
            return Err(Error::Denied);
        }
        if self.expired(now) {
            return Err(Error::Expired);
        }
        if r.snapshot != self.fingerprint {
            return Err(Error::Stale);
        }
        let (source_id, revision, artifact) = match &self.payload {
            Payload::Hf {
                repo,
                revision,
                artifacts,
                license,
            } => {
                if license.as_ref().is_some_and(|v| v != &r.license) {
                    return Err(Error::Denied);
                }
                (
                    format!("hf:{repo}"),
                    revision.clone(),
                    artifacts.iter().find(|a| a.name == r.artifact),
                )
            }
            Payload::Ollama {
                namespace,
                model,
                manifest,
                artifacts,
                standalone_candidate: true,
                ..
            } => (
                format!("ollama:{namespace}/{model}"),
                hex(*manifest),
                artifacts.iter().find(|a| a.name == r.artifact),
            ),
            _ => return Err(Error::Unsupported),
        };
        let a = artifact.ok_or(Error::Invalid)?;
        let origin = match &self.payload {
            Payload::Hf { repo, revision, .. } => format!(
                "https://huggingface.co/{repo}/resolve/{revision}/{}",
                a.name
            ),
            Payload::Ollama {
                namespace, model, ..
            } => format!(
                "https://registry.ollama.ai/v2/{namespace}/{model}/blobs/sha256:{}",
                a.digest
            ),
            _ => return Err(Error::Unsupported),
        };
        // Namespaced immutable artifact identity. No CDN URL persisted or inferred.
        let entry = Entry {
            key: Key {
                model: format!("model-{}", hex(hash(source_id.as_bytes()))),
                version: revision.clone(),
                variant: format!("file-{}", hex(hash(a.name.as_bytes()))),
            },
            publisher: r.publisher,
            license: r.license,
            architecture: r.architecture,
            quantization: r.quantization,
            file_type: None,
            parameters: None,
            bytes: a.bytes,
            context: None,
            vision: Capability::Unknown,
            tools: Capability::Unknown,
            blob_sha256: a.digest.clone(),
            source_revision: revision,
            homepage: None,
        };
        marketplace::encode(vec![entry.clone()]).map_err(|_| Error::Invalid)?;
        Ok(Candidate {
            entry,
            source: self.source,
            provenance: r.provenance,
            owner,
            expires: self.expires,
            issued: now,
            origin,
        })
    }
}

pub struct DownloadReview {
    owner: Hash,
    entry: Entry,
    origin: String,
    provenance: Hash,
    issued: u64,
    expires: u64,
    fingerprint: Hash,
}
impl DownloadReview {
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn entry(&self) -> &Entry {
        &self.entry
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub(crate) fn consume(
        self,
        owner: Hash,
        confirmed: Hash,
        now: u64,
    ) -> Result<(Entry, String, Hash, u64)> {
        if owner != self.owner || confirmed != self.fingerprint {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok((self.entry, self.origin, self.provenance, self.expires))
    }
}
impl Candidate {
    /// Separate exact license/artifact consent, not inherited from review
    /// or catalog merge. Binds the first-party immutable origin.
    pub fn preview_download(
        &self,
        owner: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<DownloadReview> {
        self.checked_entry(owner, now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        let expires = self
            .expires
            .min(now.checked_add(300_000).ok_or(Error::Capacity)?);
        let mut h = Sha256::new();
        h.update(b"f17-upstream-download-review-v1");
        h.update(owner);
        h.update(self.source);
        h.update(self.provenance);
        field(&mut h, self.origin.as_bytes());
        h.update(hash(
            &serde_json::to_vec(&self.entry).map_err(|_| Error::Parse)?,
        ));
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        Ok(DownloadReview {
            owner,
            entry: self.entry.clone(),
            origin: self.origin.clone(),
            provenance: self.provenance,
            issued: now,
            expires,
            fingerprint: h.finalize().into(),
        })
    }
}

// Public upstream metadata does not grant acquisition; the operator CLI uses fresh Snapshot::review and separate DownloadReview before creating Spec.
