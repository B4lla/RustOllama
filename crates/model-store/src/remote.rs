//! Curated, public-only provider metadata contracts and explicit selection.
//! No request in idle; no credentials, inferred license or runtime claims.
pub mod cache;
#[cfg(feature = "remote-http-lab")]
pub mod http;
use crate::{
    Error, Result,
    acquisition::{Review, Source, Spec},
    digest, require_id,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_METADATA: usize = 2 * 1024 * 1024;
pub const MAX_RESULTS: usize = 64;
pub const MAX_FILES: usize = 1024;
const HF: &str = "huggingface.co";
const OLLAMA: &str = "registry.ollama.ai";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Query {
    HuggingFaceSearch { term: String, limit: u32 },
    HuggingFaceRevision { repo: String, revision: String },
    OllamaManifest { repository: String, tag: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    host: String,
    path: String,
}
impl Endpoint {
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    #[cfg(feature = "remote-http-lab")]
    fn url(&self) -> String {
        format!("https://{}{}", self.host, self.path)
    }
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn repository(s: &str) -> bool {
    s.len() <= 256 && s.split('/').count() == 2 && s.split('/').all(component)
}
fn filename(s: &str) -> bool {
    s.len() <= 512 && s.split('/').count() <= 8 && s.split('/').all(component)
}
fn revision(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn label(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn digest_field(s: &str) -> Result<String> {
    let s = s.strip_prefix("sha256:").ok_or(Error::Integrity)?;
    require_id(s)?;
    Ok(s.into())
}
pub fn strong_etag(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=256).contains(&b.len())
        && b[0] == b'"'
        && b[b.len() - 1] == b'"'
        && b[1..b.len() - 1]
            .iter()
            .all(|v| *v == 0x21 || (0x23..=0x7e).contains(v))
}
pub fn cache_etag(s: &str) -> bool {
    strong_etag(s) || s.strip_prefix("W/").is_some_and(strong_etag)
}
impl Query {
    pub fn endpoint(&self) -> Result<Endpoint> {
        let (host, path) = match self {
            Self::HuggingFaceSearch { term, limit } => {
                if term.is_empty()
                    || term.len() > 128
                    || !term
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" -_.".contains(&b))
                    || *limit == 0
                    || *limit > MAX_RESULTS as u32
                {
                    return Err(Error::Protocol);
                }
                (
                    HF,
                    format!(
                        "/api/models?search={}&filter=gguf&limit={limit}",
                        term.replace(' ', "%20")
                    ),
                )
            }
            Self::HuggingFaceRevision {
                repo,
                revision: rev,
            } => {
                if !repository(repo) || !revision(rev) {
                    return Err(Error::Protocol);
                }
                (HF, format!("/api/models/{repo}/revision/{rev}?blobs=true"))
            }
            Self::OllamaManifest {
                repository: repo,
                tag,
            } => {
                if !repository(repo) || !component(tag) {
                    return Err(Error::Protocol);
                }
                (OLLAMA, format!("/v2/{repo}/manifests/{tag}"))
            }
        };
        Ok(Endpoint {
            host: host.into(),
            path,
        })
    }
    pub fn key(&self) -> Result<String> {
        self.endpoint()?;
        Ok(digest(&serde_json::to_vec(&(
            "rust-ai-remote-query-v1",
            self,
        ))?))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSummary {
    pub repo: String,
    pub revision: Option<String>,
    pub author: Option<String>,
    pub license: Option<String>,
    pub private: Option<bool>,
    pub gated: Option<bool>,
    pub downloads: Option<u64>,
    pub tags: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ArtifactKind {
    SingleGgufCandidate,
    ShardOrProjector,
    Other,
    RegistryWeights,
    RegistryAuxiliary,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub name: String,
    pub kind: ArtifactKind,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDetail {
    pub source: Source,
    pub model: ModelSummary,
    pub artifacts: Vec<Artifact>,
    pub manifest_sha256: Option<String>,
    pub author_verified: bool,
    pub runtime_validated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CatalogData {
    Search(Vec<ModelSummary>),
    Detail(ModelDetail),
}
#[derive(Deserialize)]
struct HfLfs {
    sha256: String,
    size: u64,
}
#[derive(Deserialize)]
struct HfFile {
    rfilename: String,
    size: Option<u64>,
    lfs: Option<HfLfs>,
}
#[derive(Deserialize)]
struct HfCard {
    license: Option<String>,
}
#[derive(Deserialize)]
struct HfModel {
    id: String,
    sha: Option<String>,
    author: Option<String>,
    private: Option<bool>,
    gated: Option<serde_json::Value>,
    downloads: Option<u64>,
    tags: Option<Vec<String>>,
    #[serde(rename = "cardData")]
    card_data: Option<HfCard>,
    siblings: Option<Vec<HfFile>>,
}
fn summary(m: &HfModel) -> Result<ModelSummary> {
    if !repository(&m.id)
        || m.sha.as_ref().is_some_and(|s| !revision(s))
        || m.author.as_ref().is_some_and(|s| !label(s, 128))
    {
        return Err(Error::Protocol);
    }
    let tags = m.tags.clone().unwrap_or_default();
    if tags.len() > 256 || tags.iter().any(|s| !label(s, 128)) {
        return Err(Error::Limit);
    }
    let license = m.card_data.as_ref().and_then(|c| c.license.clone());
    if license.as_ref().is_some_and(|s| !label(s, 256)) {
        return Err(Error::Protocol);
    }
    let gated = match &m.gated {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Bool(b)) => Some(*b),
        Some(serde_json::Value::String(s)) if s == "auto" || s == "manual" => Some(true),
        _ => return Err(Error::Protocol),
    };
    Ok(ModelSummary {
        repo: m.id.clone(),
        revision: m.sha.clone(),
        author: m.author.clone(),
        license,
        private: m.private,
        gated,
        downloads: m.downloads,
        tags,
    })
}
fn kind(name: &str) -> ArtifactKind {
    let n = name.to_ascii_lowercase();
    if !n.ends_with(".gguf") {
        return ArtifactKind::Other;
    }
    // Conservative hints only; a candidate is not a validated GGUF.
    if n.contains("mmproj") || n.contains("projector") || n.contains("-of-") {
        ArtifactKind::ShardOrProjector
    } else {
        ArtifactKind::SingleGgufCandidate
    }
}
#[derive(Deserialize)]
struct RegistryDescriptor {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: u64,
}
#[derive(Deserialize)]
struct RegistryManifest {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "mediaType")]
    media_type: String,
    config: RegistryDescriptor,
    layers: Vec<RegistryDescriptor>,
}
fn registry_artifact(d: RegistryDescriptor, weight: bool) -> Result<Artifact> {
    if !label(&d.media_type, 256) {
        return Err(Error::Protocol);
    }
    let sha = digest_field(&d.digest)?;
    if weight && d.size == 0 {
        return Err(Error::Integrity);
    }
    Ok(Artifact {
        name: format!("{}:{}", d.media_type, sha),
        kind: if weight {
            ArtifactKind::RegistryWeights
        } else {
            ArtifactKind::RegistryAuxiliary
        },
        sha256: Some(sha),
        bytes: Some(d.size),
    })
}
/// Parse bounded metadata from a separately authorized official response.
/// Raw upstream data is not a trust or authorization token.
pub fn parse(query: &Query, body: &[u8]) -> Result<CatalogData> {
    query.endpoint()?;
    if body.is_empty() || body.len() > MAX_METADATA {
        return Err(Error::Limit);
    }
    match query {
        Query::HuggingFaceSearch { limit, .. } => {
            let m: Vec<HfModel> = serde_json::from_slice(body)?;
            if m.len() > *limit as usize {
                return Err(Error::Limit);
            }
            let mut ids = BTreeSet::new();
            let mut out = Vec::new();
            for row in m {
                let s = summary(&row)?;
                if !ids.insert(s.repo.clone()) {
                    return Err(Error::Integrity);
                }
                out.push(s);
            }
            Ok(CatalogData::Search(out))
        }
        Query::HuggingFaceRevision {
            repo,
            revision: rev,
        } => {
            let m: HfModel = serde_json::from_slice(body)?;
            let s = summary(&m)?;
            if &s.repo != repo || s.revision.as_deref() != Some(rev) {
                return Err(Error::Stale);
            }
            let mut files = Vec::new();
            let mut names = BTreeSet::new();
            for f in m.siblings.ok_or(Error::Protocol)? {
                if files.len() >= MAX_FILES
                    || !filename(&f.rfilename)
                    || !names.insert(f.rfilename.clone())
                {
                    return Err(Error::Limit);
                }
                let (sha, bytes) = if let Some(l) = f.lfs {
                    require_id(&l.sha256)?;
                    if f.size.is_some_and(|n| n != l.size) {
                        return Err(Error::Integrity);
                    }
                    (Some(l.sha256), Some(l.size))
                } else {
                    (None, f.size)
                };
                files.push(Artifact {
                    kind: kind(&f.rfilename),
                    name: f.rfilename,
                    sha256: sha,
                    bytes,
                });
            }
            Ok(CatalogData::Detail(ModelDetail {
                source: Source::HuggingFace,
                model: s,
                artifacts: files,
                manifest_sha256: None,
                author_verified: false,
                runtime_validated: false,
            }))
        }
        Query::OllamaManifest { repository, .. } => {
            let m: RegistryManifest = serde_json::from_slice(body)?;
            if m.schema_version != 2
                || !matches!(
                    m.media_type.as_str(),
                    "application/vnd.docker.distribution.manifest.v2+json"
                        | "application/vnd.oci.image.manifest.v1+json"
                )
                || m.layers.is_empty()
                || m.layers.len() > 64
            {
                return Err(Error::Unsupported);
            }
            let mut files = vec![registry_artifact(m.config, false)?];
            let mut weights = 0;
            for d in m.layers {
                let weight = d.media_type == "application/vnd.ollama.image.model";
                if weight {
                    weights += 1;
                }
                files.push(registry_artifact(d, weight)?);
            }
            if weights != 1 {
                return Err(Error::Unsupported);
            }
            let sha = digest(body);
            Ok(CatalogData::Detail(ModelDetail {
                source: Source::Ollama,
                model: ModelSummary {
                    repo: repository.clone(),
                    revision: Some(sha.clone()),
                    author: None,
                    license: None,
                    private: None,
                    gated: None,
                    downloads: None,
                    tags: Vec::new(),
                },
                artifacts: files,
                manifest_sha256: Some(sha),
                author_verified: false,
                runtime_validated: false,
            }))
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub text: Option<String>,
    pub license: Option<String>,
    pub public_only: bool,
}
pub fn filter(rows: &[ModelSummary], f: &Filter) -> Result<Vec<ModelSummary>> {
    if rows.len() > MAX_RESULTS
        || f.text.as_ref().is_some_and(|s| !label(s, 128))
        || f.license.as_ref().is_some_and(|s| !label(s, 256))
    {
        return Err(Error::Limit);
    }
    let text = f.text.as_ref().map(|s| s.to_ascii_lowercase());
    Ok(rows
        .iter()
        .filter(|m| {
            (!f.public_only || (m.private == Some(false) && m.gated == Some(false)))
                && f.license
                    .as_ref()
                    .is_none_or(|l| m.license.as_ref() == Some(l))
                && text
                    .as_ref()
                    .is_none_or(|q| m.repo.to_ascii_lowercase().contains(q))
        })
        .cloned()
        .collect())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSelection {
    pub query: Query,
    pub detail_sha256: String,
    pub artifact: Artifact,
    pub endpoint: Endpoint,
    pub license_observed: Option<String>,
    pub omitted_artifacts: usize,
    pub publisher_verified: bool,
}
/// Derive selection only from the actual bounded metadata bytes and query.
/// Public HF only, exact pinned commit and LFS SHA-256; registry weights
/// only, pinned manifest digest and blob digest. Auxiliary layers omitted.
pub fn select(query: &Query, body: &[u8], name: &str) -> Result<ArtifactSelection> {
    let CatalogData::Detail(d) = parse(query, body)? else {
        return Err(Error::State);
    };
    let mut matches = d.artifacts.iter().filter(|a| a.name == name);
    let a = matches.next().ok_or(Error::Missing)?;
    if matches.next().is_some() {
        return Err(Error::Integrity);
    }
    let sha = a.sha256.as_ref().ok_or(Error::Integrity)?;
    require_id(sha)?;
    if a.bytes.is_none_or(|n| n == 0) {
        return Err(Error::Integrity);
    }
    let endpoint = match query {
        Query::HuggingFaceRevision {
            repo,
            revision: rev,
        } => {
            if d.model.private != Some(false)
                || d.model.gated != Some(false)
                || a.kind != ArtifactKind::SingleGgufCandidate
            {
                return Err(Error::Unsupported);
            }
            Endpoint {
                host: HF.into(),
                path: format!("/{repo}/resolve/{rev}/{}", a.name),
            }
        }
        Query::OllamaManifest { repository, .. } if a.kind == ArtifactKind::RegistryWeights => {
            Endpoint {
                host: OLLAMA.into(),
                path: format!("/v2/{repository}/blobs/sha256:{sha}"),
            }
        }
        _ => return Err(Error::Unsupported),
    };
    Ok(ArtifactSelection {
        query: query.clone(),
        detail_sha256: digest(body),
        artifact: a.clone(),
        endpoint,
        license_observed: d.model.license,
        omitted_artifacts: d.artifacts.len().saturating_sub(1),
        publisher_verified: false,
    })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadPlan {
    pub selection: ArtifactSelection,
    pub spec: Spec,
    pub plan_sha256: String,
}
/// Host must independently establish source and license review. An unknown
/// license is not automatically accepted; the explicit reviewed license
/// label is bound to the plan and never treated as publisher verification.
pub fn download_plan(
    query: &Query,
    body: &[u8],
    name: &str,
    etag: &str,
    review: Review,
    license: &str,
    weights_only: bool,
) -> Result<DownloadPlan> {
    if !review.download_confirmed
        || !review.license_reviewed
        || !review.source_verified
        || !weights_only
        || !label(license, 256)
    {
        return Err(Error::State);
    }
    let selection = select(query, body, name)?;
    if selection
        .license_observed
        .as_ref()
        .is_some_and(|s| s != license)
    {
        return Err(Error::Stale);
    }
    let sha = selection.artifact.sha256.clone().ok_or(Error::Integrity)?;
    let bytes = selection.artifact.bytes.ok_or(Error::Integrity)?;
    let source = match query {
        Query::HuggingFaceRevision { .. } => Source::HuggingFace,
        Query::OllamaManifest { .. } => Source::Ollama,
        _ => return Err(Error::State),
    };
    let origin = digest(&serde_json::to_vec(&(
        "rust-ai-remote-origin-v1",
        &selection,
        license,
    ))?);
    let spec = Spec {
        source,
        origin,
        sha256: sha,
        bytes,
        etag: etag.into(),
    };
    spec.validate()?;
    let hash = digest(&serde_json::to_vec(&(
        "rust-ai-remote-download-v1",
        &selection,
        &spec,
        license,
    ))?);
    Ok(DownloadPlan {
        selection,
        spec,
        plan_sha256: hash,
    })
}
