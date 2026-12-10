//! Explicit read-only inspection of a legacy Ollama single manifest.
//! No daemon, discovery, network, model execution, templates or auxiliary
//! activation. The source must be a quiescent, trusted local directory.
use super::{
    Error, Imported, Limits, Result, Store, digest, existing, no_link, read_record, require_id,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MODEL: &str = "application/vnd.ollama.image.model";
const LEGACY_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const MAX_LAYERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: u64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalManifest {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "mediaType")]
    media_type: String,
    config: Descriptor,
    layers: Vec<Descriptor>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layer {
    pub media_type: String,
    pub sha256: String,
    pub bytes: u64,
    pub present_size_matches: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preview {
    pub manifest_sha256: String,
    pub weights: Layer,
    pub config: Layer,
    pub auxiliary: Vec<Layer>,
    pub weights_are_gguf: bool,
    pub runtime_validated: bool,
}
fn component(s: &str) -> bool {
    !s.is_empty()&&s.len()<=128&&s!="."&&s!=".."&&!s.ends_with('.')&&
        s.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.".contains(&b))&&
        // reject Windows device aliases, including names with extensions
        !matches!(s.split('.').next().unwrap_or("").to_ascii_uppercase().as_str(),
            "CON"|"PRN"|"AUX"|"NUL"|"COM0"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|
            "LPT0"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
}
fn dir(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_dir() {
        return Err(Error::UnsafePath);
    }
    Ok(())
}
fn blob_path(root: &Path, sha: &str) -> Result<PathBuf> {
    require_id(sha)?;
    let d = root.join("blobs");
    dir(&d)?;
    Ok(d.join(format!("sha256-{sha}")))
}
fn path(root: &Path, parts: &[&str]) -> Result<PathBuf> {
    if parts.len() != 4 || !parts.iter().all(|p| component(p)) {
        return Err(Error::UnsafePath);
    }
    dir(root)?;
    let mut p = root.join("manifests");
    dir(&p)?;
    for item in &parts[..3] {
        p.push(item);
        dir(&p)?;
    }
    p.push(parts[3]);
    Ok(p)
}
fn layer(root: &Path, d: &Descriptor) -> Result<Layer> {
    let sha = d.digest.strip_prefix("sha256:").ok_or(Error::InvalidId)?;
    require_id(sha)?;
    if d.media_type.is_empty()
        || d.media_type.len() > 256
        || d.media_type.chars().any(char::is_control)
    {
        return Err(Error::Protocol);
    }
    let present = super::regular(&blob_path(root, sha)?)?.is_some_and(|m| m.len() == d.size);
    Ok(Layer {
        media_type: d.media_type.clone(),
        sha256: sha.into(),
        bytes: d.size,
        present_size_matches: present,
    })
}
/// Only four explicit legacy path components: registry, namespace, name, tag.
/// No recursive scanning, fallback to latest, or manifest index selection.
pub fn preview(root: &Path, parts: &[&str]) -> Result<Preview> {
    let bytes = read_record(&path(root, parts)?)?;
    let m: ExternalManifest = serde_json::from_slice(&bytes)?;
    if m.schema_version != 2
        || !matches!(m.media_type.as_str(), LEGACY_MANIFEST | OCI_MANIFEST)
        || m.layers.is_empty()
        || m.layers.len() > MAX_LAYERS
    {
        return Err(Error::Unsupported);
    }
    let mut weights = None;
    let mut auxiliary = Vec::new();
    for d in &m.layers {
        let l = layer(root, d)?;
        if l.media_type == MODEL {
            if weights.is_some() || l.bytes == 0 {
                return Err(Error::Unsupported);
            }
            weights = Some(l);
        } else {
            auxiliary.push(l);
        }
    }
    let weights = weights.ok_or(Error::Unsupported)?;
    let config = layer(root, &m.config)?;
    let weights_are_gguf = if weights.present_size_matches {
        let mut file = fs::File::open(blob_path(root, &weights.sha256)?)?;
        let mut header = [0; 24];
        file.read_exact(&mut header).is_ok()
            && ai_gguf_format::read_header(header.as_slice()).is_ok()
    } else {
        false
    };
    Ok(Preview {
        manifest_sha256: digest(&bytes),
        weights,
        config,
        auxiliary,
        weights_are_gguf,
        runtime_validated: false,
    })
}
impl Store {
    /// Import only GGUF weights, with an explicit review of what is omitted.
    /// No tag creation, config/template/license/projector import, or external
    /// mutation. Manifest checksum is a selection precondition, not trust.
    pub fn import_ollama_weights(
        &mut self,
        root: &Path,
        parts: &[&str],
        reviewed: &Preview,
        accept_weights_only: bool,
        limits: Limits,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Imported> {
        if !accept_weights_only {
            return Err(Error::State);
        }
        let now = preview(root, parts)?;
        if &now != reviewed {
            return Err(Error::Stale);
        }
        if !now.weights.present_size_matches || !now.weights_are_gguf {
            return Err(Error::Integrity);
        }
        let source = blob_path(root, &now.weights.sha256)?;
        if existing(&source)?.len() != now.weights.bytes {
            return Err(Error::Integrity);
        }
        // Never import a source inside the destination store or initialize
        // the destination inside the Ollama installation. Trusted roots only.
        let root = root.canonicalize()?;
        if self.root.starts_with(&root) || root.starts_with(&self.root) {
            return Err(Error::UnsafePath);
        }
        let label = format!("ollama-legacy-weights:{}", now.manifest_sha256);
        self.import_checked(
            &source,
            Some(&label),
            Some(&now.weights.sha256),
            Some(now.weights.bytes),
            limits,
            progress,
        )
    }
}
