//! F24 versioned canonical artifacts. SHA-256 provides content integrity,
//! not node identity; the authority must independently authenticate provenance.
use super::{Capability, collector, integration, registry};
use crate::transport::Digest;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};

pub const VERSION: u16 = 1;
pub const MAX_EVENT_BYTES: usize = 32 * 1024;
pub const MAX_SETTINGS_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_BUNDLE_BYTES: usize = 16 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Encoding,
    NonCanonical,
    Integrity,
    Scope,
    Authority,
}
#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    version: u16,
    kind: String,
    body: T,
}

pub fn hash(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
pub(super) fn encode<T: Serialize>(kind: &str, body: &T, max: usize) -> Result<Vec<u8>, Error> {
    let bytes = serde_json::to_vec(&Envelope {
        version: VERSION,
        kind: kind.into(),
        body,
    })
    .map_err(|_| Error::Encoding)?;
    if bytes.len() > max {
        return Err(Error::Limit);
    }
    Ok(bytes)
}
pub(super) fn decode<T: Serialize + DeserializeOwned>(
    kind: &str,
    bytes: &[u8],
    max: usize,
) -> Result<T, Error> {
    if bytes.is_empty() || bytes.len() > max {
        return Err(Error::Limit);
    }
    let e: Envelope<T> = serde_json::from_slice(bytes).map_err(|_| Error::Encoding)?;
    if e.version != VERSION || e.kind != kind {
        return Err(Error::Invalid);
    }
    // A single canonical representation: rejects alternate key order, unknown
    // fields, whitespace, alternative numeric representations and duplicate keys.
    if encode(kind, &e.body, max)? != bytes {
        return Err(Error::NonCanonical);
    }
    Ok(e.body)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ScopedEvent<E> {
    scope: Digest,
    event: E,
}
pub fn encode_event(scope: Digest, event: &registry::Event) -> Result<Vec<u8>, Error> {
    if !super::present(scope)
        || event.version != registry::JOURNAL_VERSION
        || event.revision == 0
        || event.revision > registry::MAX_EVENTS as u64
    {
        return Err(Error::Invalid);
    }
    match &event.action {
        registry::Action::Register { decision, .. } if decision.manifest().key.scope != scope => {
            return Err(Error::Scope);
        }
        registry::Action::Admit { review, .. } | registry::Action::AdmitReserved { review, .. }
            if review.manifest.key.scope != scope =>
        {
            return Err(Error::Scope);
        }
        _ => (),
    }
    encode(
        "f24-journal-event",
        &ScopedEvent { scope, event },
        MAX_EVENT_BYTES,
    )
}
pub fn decode_event(
    scope: Digest,
    bytes: &[u8],
    expected: Digest,
) -> Result<registry::Event, Error> {
    if bytes.len() > MAX_EVENT_BYTES {
        return Err(Error::Limit);
    }
    if hash(bytes) != expected {
        return Err(Error::Integrity);
    }
    let e: ScopedEvent<registry::Event> = decode("f24-journal-event", bytes, MAX_EVENT_BYTES)?;
    if e.scope != scope {
        return Err(Error::Scope);
    }
    encode_event(scope, &e.event)?;
    Ok(e.event)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsDocument {
    pub scope: Digest,
    pub revision: u64,
    pub catalog_revision: u64,
    pub entries: Vec<integration::Setting>,
}
impl SettingsDocument {
    fn validate(&self) -> Result<(), Error> {
        if !super::present(self.scope)
            || self.revision == 0
            || self.catalog_revision == 0
            || self.entries.len() > integration::MAX_CATALOG
        {
            return Err(Error::Invalid);
        }
        for (i, s) in self.entries.iter().enumerate() {
            if s.key.scope != self.scope
                || !s.key.valid()
                || s.catalog_revision == 0
                || s.catalog_revision > self.catalog_revision
                || !super::present(s.review)
                || s.expires_at == 0
                || self.entries[..i].iter().any(|e| e.key == s.key)
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
    pub fn from_settings(
        scope: Digest,
        settings: &integration::Settings,
        catalog: &integration::Catalog,
    ) -> Result<Self, Error> {
        let doc = Self {
            scope,
            revision: settings.revision(),
            catalog_revision: catalog.revision(),
            entries: settings.snapshot().to_vec(),
        };
        doc.validate()?;
        Ok(doc)
    }
    /// Restored flags are OFF even if wall/monotonic clocks appear unchanged.
    /// A new authenticated review is needed in the current boot.
    pub fn restore_disabled(&self) -> Result<integration::Settings, Error> {
        self.validate()?;
        Ok(integration::Settings::restore_disabled(
            self.revision,
            self.entries.clone(),
        ))
    }
}
pub fn encode_settings(doc: &SettingsDocument) -> Result<Vec<u8>, Error> {
    doc.validate()?;
    encode("f24-settings", doc, MAX_SETTINGS_BYTES)
}
pub fn decode_settings(
    scope: Digest,
    bytes: &[u8],
    expected: Digest,
) -> Result<SettingsDocument, Error> {
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(Error::Limit);
    }
    if hash(bytes) != expected {
        return Err(Error::Integrity);
    }
    let doc: SettingsDocument = decode("f24-settings", bytes, MAX_SETTINGS_BYTES)?;
    if doc.scope != scope {
        return Err(Error::Scope);
    }
    doc.validate()?;
    Ok(doc)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDocument {
    pub scope: Digest,
    pub revision: u64,
    pub entries: Vec<Capability>,
}
impl CatalogDocument {
    fn validate(&self) -> Result<(), Error> {
        if !super::present(self.scope)
            || self.entries.len() > integration::MAX_CATALOG
            || self.entries.iter().any(|c| c.key.scope != self.scope)
        {
            return Err(Error::Scope);
        }
        integration::Catalog::new(self.revision, self.entries.clone())
            .map_err(|_| Error::Invalid)?;
        Ok(())
    }
    pub fn from_catalog(scope: Digest, catalog: &integration::Catalog) -> Result<Self, Error> {
        let doc = Self {
            scope,
            revision: catalog.revision(),
            entries: catalog.snapshot().to_vec(),
        };
        doc.validate()?;
        Ok(doc)
    }
    /// Historical observations stay in this document for inspection only.
    /// A usable Catalog restored from disk carries Unknown for every key:
    /// the host must obtain fresh authenticated observations in this boot.
    pub fn inspection_catalog(&self) -> Result<integration::Catalog, Error> {
        self.validate()?;
        let entries = self
            .entries
            .iter()
            .map(|c| Capability {
                key: c.key,
                support: super::Support::Unknown,
                upstream: [0; 32],
                physical: [0; 32],
                observed_at: 0,
            })
            .collect();
        integration::Catalog::new(self.revision, entries).map_err(|_| Error::Invalid)
    }
}
pub fn encode_catalog(doc: &CatalogDocument) -> Result<Vec<u8>, Error> {
    doc.validate()?;
    encode("f24-catalog", doc, MAX_SETTINGS_BYTES)
}
pub fn decode_catalog(
    scope: Digest,
    bytes: &[u8],
    expected: Digest,
) -> Result<CatalogDocument, Error> {
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(Error::Limit);
    }
    if hash(bytes) != expected {
        return Err(Error::Integrity);
    }
    let doc: CatalogDocument = decode("f24-catalog", bytes, MAX_SETTINGS_BYTES)?;
    if doc.scope != scope {
        return Err(Error::Scope);
    }
    doc.validate()?;
    Ok(doc)
}

#[derive(Serialize, Deserialize)]
struct BundleBody {
    bundle: collector::Bundle,
    raw: Vec<collector::Raw>,
}
fn shape(bundle: &collector::Bundle, raw: &[collector::Raw]) -> Result<(), Error> {
    if !bundle.manifest.valid()
        || !super::present(bundle.campaign)
        || raw.is_empty()
        || raw.len() > 2 * super::MAX_REPEATS + 3
    {
        return Err(Error::Limit);
    }
    let mut total = 0usize;
    for r in raw {
        if r.ttft_samples_micros.len() > collector::MAX_TTFT_PER_RUN
            || r.peaks.len() > collector::MAX_DOMAINS
        {
            return Err(Error::Limit);
        }
        total = total
            .checked_add(r.ttft_samples_micros.len())
            .ok_or(Error::Limit)?;
        if total > collector::MAX_TTFT_TOTAL {
            return Err(Error::Limit);
        }
    }
    Ok(())
}
/// The root document contains a zero evidence field to avoid a self-hash
/// cycle. CAS stores exactly these bytes; the external bundle receives its hash.
pub fn seal_bundle(
    mut bundle: collector::Bundle,
    raw: &[collector::Raw],
) -> Result<(collector::Bundle, Vec<u8>), Error> {
    shape(&bundle, raw)?;
    bundle.evidence = [0; 32];
    let bytes = encode(
        "f24-evidence-bundle",
        &BundleBody {
            bundle,
            raw: raw.to_vec(),
        },
        MAX_BUNDLE_BYTES,
    )?;
    bundle.evidence = hash(&bytes);
    Ok((bundle, bytes))
}
/// Source must be an already authenticated, scope-authorized CAS read. The
/// receipt must be verified by the authority against node identity, the
/// actual work/placement/quality, and the referenced raw/aggregate artifacts.
pub trait Authority {
    fn authorize(
        &mut self,
        scope: Digest,
        root: Digest,
        provenance: Digest,
        bundle: &collector::Bundle,
        raw: &[collector::Raw],
    ) -> bool;
}
pub struct CasVerifier<A: Authority> {
    scope: Digest,
    root: Digest,
    provenance: Digest,
    bytes: Vec<u8>,
    authority: A,
}
impl<A: Authority> CasVerifier<A> {
    pub fn new(
        scope: Digest,
        root: Digest,
        provenance: Digest,
        bytes: Vec<u8>,
        authority: A,
    ) -> Result<Self, Error> {
        if ![scope, root, provenance].into_iter().all(super::present) {
            return Err(Error::Invalid);
        }
        if bytes.len() > MAX_BUNDLE_BYTES {
            return Err(Error::Limit);
        }
        if hash(&bytes) != root {
            return Err(Error::Integrity);
        }
        let body: BundleBody = decode("f24-evidence-bundle", &bytes, MAX_BUNDLE_BYTES)?;
        if body.bundle.evidence != [0; 32] || body.bundle.manifest.key.scope != scope {
            return Err(Error::Scope);
        }
        shape(&body.bundle, &body.raw)?;
        Ok(Self {
            scope,
            root,
            provenance,
            bytes,
            authority,
        })
    }
}
impl<A: Authority> collector::Verify for CasVerifier<A> {
    fn verify(&mut self, bundle: &collector::Bundle, raw: &[collector::Raw]) -> bool {
        if bundle.evidence != self.root || bundle.manifest.key.scope != self.scope {
            return false;
        }
        let Ok((sealed, bytes)) = seal_bundle(*bundle, raw) else {
            return false;
        };
        sealed == *bundle
            && bytes == self.bytes
            && self
                .authority
                .authorize(self.scope, self.root, self.provenance, bundle, raw)
    }
}
