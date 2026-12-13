//! D133/D139: explicit trust roots and strict Ed25519 verification for
//! own local packages. Registry metadata and checksums alone are not trust.
//! No archive extraction, dependency fetching, process launch or OS sandbox.
use crate::{
    Action, Approval, Decision, Policy, Request, Scope, connector_artifact as artifact,
    marketplace_catalog::{self as catalog, Channel, Entry, Evidence, Trust},
};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
pub type Hash = [u8; 32];
const MAX_KEYS: usize = 256;
const MAX_PAYLOAD: usize = 16 * 1024;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const REVIEW_MS: u64 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Expired,
    Capacity,
    Signature,
    Unsupported,
    Artifact(artifact::Error),
}
impl From<artifact::Error> for Error {
    fn from(e: artifact::Error) -> Self {
        Self::Artifact(e)
    }
}
fn digest(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn scope_hash(h: &mut Sha256, s: &Scope) {
    for x in [
        s.owner.as_str(),
        s.workspace.as_str(),
        s.project.as_ref().map_or("", |x| x.as_str()),
        s.conversation.as_ref().map_or("", |x| x.as_str()),
    ] {
        field(h, x.as_bytes());
    }
}
fn text(s: &str, n: usize) -> bool {
    !s.is_empty() && s.len() <= n && s.trim() == s && !s.chars().any(char::is_control)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    WindowsX86_64,
    LinuxX86_64,
    WindowsAarch64,
    LinuxAarch64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u16,
    pub connector: String,
    pub release: String,
    pub publisher: String,
    pub license: String,
    pub artifact_sha256: Hash,
    pub bytes: u64,
    pub platform: Platform,
    pub permissions: Hash,
    pub protocol: String,
    pub capabilities: Vec<String>,
    // v1 supports a single inert raw artifact with no dependency resolver.
    // Unknown formats, scripts, command lines or archive entries fail closed.
    pub format: Format,
    pub not_before_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    RawStdio,
}
impl Manifest {
    fn validate(&self) -> Result<(), Error> {
        if self.version != 1 || self.protocol != "mcp" {
            return Err(Error::Unsupported);
        }
        if self.capabilities.len() > 32
            || !self.capabilities.iter().all(|c| catalog::part(c))
            || self.capabilities.iter().collect::<BTreeSet<_>>().len() != self.capabilities.len()
        {
            return Err(Error::Invalid);
        }
        if !catalog::part(&self.connector)
            || !catalog::part(&self.release)
            || !text(&self.publisher, 128)
            || !text(&self.license, 128)
            || self.artifact_sha256 == [0; 32]
            || self.permissions == [0; 32]
            || !(1..=MAX_BYTES).contains(&self.bytes)
            || self.not_before_ms == 0
            || self.expires_ms <= self.not_before_ms
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|_| Error::Invalid)
    }
    pub fn parse(raw: &[u8]) -> Result<Self, Error> {
        if raw.is_empty() || raw.len() > MAX_PAYLOAD {
            return Err(Error::Capacity);
        }
        let m: Self = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
        if m.encode()?.as_slice() != raw {
            return Err(Error::Invalid);
        }
        Ok(m)
    }
    /// Detached signature covers canonical manifest bytes with a domain
    /// prefix. Entry.manifest_sha256 is hash of canonical bytes, not of signature.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, Error> {
        let raw = self.encode()?;
        let mut out = b"rust-ai-owned-connector-manifest-v1\0".to_vec();
        out.extend((raw.len() as u64).to_le_bytes());
        out.extend(raw);
        Ok(out)
    }
}
/// Trusted host supplies keys after a separate publisher/key review. A key
/// is restricted to exactly one publisher AND connector, not merely a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub public: [u8; 32],
    pub publisher: String,
    pub connector: String,
    pub not_before_ms: u64,
    pub expires_ms: u64,
}
impl Key {
    pub fn id(&self) -> Hash {
        digest(&self.public)
    }
    fn validate(&self) -> Result<(), Error> {
        if !text(&self.publisher, 128)
            || !catalog::part(&self.connector)
            || self.not_before_ms == 0
            || self.expires_ms <= self.not_before_ms
        {
            return Err(Error::Invalid);
        }
        let key = VerifyingKey::from_bytes(&self.public).map_err(|_| Error::Signature)?;
        if key.is_weak() {
            return Err(Error::Signature);
        }
        Ok(())
    }
}
pub struct TrustBook {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    observed: u64,
    expires: u64,
    keys: BTreeMap<Hash, Key>,
    revoked: BTreeSet<Hash>,
}
pub struct TrustChange {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    issued: u64,
    expires: u64,
    keys: BTreeMap<Hash, Key>,
    revoked: BTreeSet<Hash>,
    request: Request,
}
impl TrustChange {
    pub fn request(&self) -> &Request {
        &self.request
    }
}
impl TrustBook {
    /// Epoch must be a fresh, host-owned incarnation. No persistence or
    /// authenticated key enrollment is implied by creation.
    pub fn new(scope: Scope, epoch: Hash) -> Result<Self, Error> {
        if scope.conversation.is_none() || epoch == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            epoch,
            revision: 0,
            observed: 0,
            expires: 0,
            keys: BTreeMap::new(),
            revoked: BTreeSet::new(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn check(&self, scope: &Scope, now: u64) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if now < self.observed {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Review a complete trust-root replacement. Removed keys are permanently
    /// revoked for this incarnation; a revoked ID cannot be re-enrolled.
    /// No trust material originates from a package or registry response.
    pub fn preview(
        &self,
        scope: &Scope,
        expected: u64,
        keys: Vec<Key>,
        revoked: Vec<Hash>,
        now: u64,
        expires: u64,
        host_authorized: bool,
    ) -> Result<TrustChange, Error> {
        self.check(scope, now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        if expected != self.revision {
            return Err(Error::Stale);
        }
        if keys.len() > MAX_KEYS || revoked.len() > MAX_KEYS {
            return Err(Error::Capacity);
        }
        if now == 0
            || expires
                .checked_sub(now)
                .is_none_or(|d| d == 0 || d > 30 * 86_400_000)
        {
            return Err(Error::Expired);
        }
        let mut next = BTreeMap::new();
        for k in keys {
            k.validate()?;
            let id = k.id();
            // Reassignment of the same key to another connector/publisher is
            // not allowed: require a fresh public key and reviewed enrollment.
            if self.keys.get(&id).is_some_and(|old| old != &k) || next.insert(id, k).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut retired = self.revoked.clone();
        let mut seen = BTreeSet::new();
        for id in revoked {
            if id == [0; 32] || !seen.insert(id) {
                return Err(Error::Invalid);
            }
            retired.insert(id);
        }
        for id in self.keys.keys() {
            if !next.contains_key(id) {
                retired.insert(*id);
            }
        }
        if retired.len() > MAX_KEYS || next.keys().any(|id| retired.contains(id)) {
            return Err(Error::Denied);
        }
        let mut h = Sha256::new();
        h.update(b"f17-own-package-trust-change-v1");
        scope_hash(&mut h, scope);
        h.update(self.epoch);
        h.update(expected.to_le_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        h.update((next.len() as u64).to_le_bytes());
        for (id, k) in &next {
            h.update(id);
            field(&mut h, k.publisher.as_bytes());
            field(&mut h, k.connector.as_bytes());
            h.update(k.not_before_ms.to_le_bytes());
            h.update(k.expires_ms.to_le_bytes());
        }
        h.update((retired.len() as u64).to_le_bytes());
        for id in &retired {
            h.update(id);
        }
        let request = Request {
            scope: scope.clone(),
            action: Action::Credential,
            fingerprint: h.finalize().into(),
        };
        Ok(TrustChange {
            scope: scope.clone(),
            epoch: self.epoch,
            revision: expected,
            issued: now,
            expires,
            keys: next,
            revoked: retired,
            request,
        })
    }
    pub fn apply(
        &mut self,
        change: TrustChange,
        policy: &Policy,
        approval: Approval,
        now: u64,
        host_authorized: bool,
    ) -> Result<u64, Error> {
        self.check(&change.scope, now)?;
        if !host_authorized || policy.decide(&change.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        if change.epoch != self.epoch || change.revision != self.revision {
            return Err(Error::Stale);
        }
        if now < change.issued || now >= change.expires || now - change.issued >= REVIEW_MS {
            return Err(Error::Expired);
        }
        if !policy
            .authorize(&change.request, Some(approval), now)
            .map_err(|_| Error::Denied)?
            .matches(&change.request, now)
        {
            return Err(Error::Denied);
        }
        let revision = self.revision.checked_add(1).ok_or(Error::Capacity)?;
        self.keys = change.keys;
        self.revoked = change.revoked;
        self.revision = revision;
        self.observed = now;
        self.expires = change.expires;
        Ok(revision)
    }
    /// Verify detached Ed25519 signature with the exact enrolled public key.
    /// No TOFU, weak key acceptance, signature fallback or package-supplied key.
    pub fn verify(
        &mut self,
        scope: &Scope,
        entry: &Entry,
        raw: &[u8],
        key_id: Hash,
        signature: &[u8],
        platform: Platform,
        now: u64,
    ) -> Result<Verified, Error> {
        self.check(scope, now)?;
        self.observed = now;
        if self.revision == 0 || now >= self.expires {
            return Err(Error::Expired);
        }
        let manifest = Manifest::parse(raw)?;
        let entry_digest = catalog::entry_digest(entry).map_err(|_| Error::Invalid)?;
        if entry.channel != Channel::LocalStdio
            || entry.key.id != manifest.connector
            || entry.key.version != manifest.release
            || entry.publisher != manifest.publisher
            || entry.license != manifest.license
            || entry.protocol != manifest.protocol
            || entry.capabilities != manifest.capabilities
            || entry.artifact_sha256 != Some(manifest.artifact_sha256)
            || entry.manifest_sha256 != digest(raw)
        {
            return Err(Error::Stale);
        }
        if manifest.platform != platform {
            return Err(Error::Unsupported);
        }
        if now < manifest.not_before_ms || now >= manifest.expires_ms {
            return Err(Error::Expired);
        }
        let k = self.keys.get(&key_id).ok_or(Error::Denied)?;
        if self.revoked.contains(&key_id)
            || k.publisher != manifest.publisher
            || k.connector != manifest.connector
        {
            return Err(Error::Denied);
        }
        if now < k.not_before_ms || now >= k.expires_ms {
            return Err(Error::Expired);
        }
        let key = VerifyingKey::from_bytes(&k.public).map_err(|_| Error::Signature)?;
        let sig = Signature::from_slice(signature).map_err(|_| Error::Signature)?;
        key.verify_strict(&manifest.signing_bytes()?, &sig)
            .map_err(|_| Error::Signature)?;
        let mut h = Sha256::new();
        h.update(b"f17-own-package-proof-v1");
        scope_hash(&mut h, scope);
        h.update(self.epoch);
        h.update(self.revision.to_le_bytes());
        h.update(entry_digest);
        h.update(key_id);
        h.update(digest(raw));
        h.update(digest(signature));
        let evidence = h.finalize().into();
        let expires = self.expires.min(k.expires_ms).min(manifest.expires_ms);
        Ok(Verified {
            scope: scope.clone(),
            epoch: self.epoch,
            revision: self.revision,
            key: key_id,
            entry: entry_digest,
            manifest,
            manifest_hash: digest(raw),
            evidence,
            issued: now,
            expires,
        })
    }
}
/// Non-constructible by an untrusted caller. Revalidate against live trust
/// book before staging and journal handoff; invalid on any trust revision.
pub struct Verified {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    key: Hash,
    entry: Hash,
    manifest: Manifest,
    manifest_hash: Hash,
    evidence: Hash,
    issued: u64,
    expires: u64,
}
impl Verified {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn evidence(&self) -> Hash {
        self.evidence
    }
    pub fn check(
        &self,
        trust: &TrustBook,
        scope: &Scope,
        entry: &Entry,
        now: u64,
    ) -> Result<(), Error> {
        trust.check(scope, now)?;
        if &self.scope != scope
            || self.epoch != trust.epoch
            || self.revision != trust.revision
            || !trust.keys.contains_key(&self.key)
            || trust.revoked.contains(&self.key)
            || catalog::entry_digest(entry).map_err(|_| Error::Invalid)? != self.entry
            || entry.manifest_sha256 != self.manifest_hash
        {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    pub fn catalog_evidence(
        &self,
        trust: &TrustBook,
        scope: &Scope,
        entry: &Entry,
        now: u64,
    ) -> Result<Evidence, Error> {
        self.check(trust, scope, entry, now)?;
        Ok(Evidence {
            key: entry.key.clone(),
            entry_digest: self.entry,
            trust: Trust::SignatureVerified,
            evidence: self.evidence,
        })
    }
    /// Staging uses the existing reviewed streaming CAS path, not a second store.
    pub fn prepare_stage(
        self,
        trust: &TrustBook,
        scope: &Scope,
        entry: &Entry,
        source: &Path,
        root: &Path,
        nonce: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<Stage, Error> {
        self.check(trust, scope, entry, now)?;
        let proof = artifact::Provenance {
            entry: self.entry,
            artifact: self.manifest.artifact_sha256,
            signature_evidence: self.evidence,
            publisher_verified: true,
        };
        let plan = artifact::Plan::prepare(
            scope,
            entry,
            proof,
            source,
            root,
            nonce,
            self.manifest.bytes,
            host_authorized,
        )?;
        Ok(Stage {
            verified: self,
            plan,
        })
    }
}
pub struct Stage {
    verified: Verified,
    plan: artifact::Plan,
}
pub struct StageReview {
    inner: artifact::Review,
    expires: u64,
}
impl Stage {
    pub fn request(&self) -> &Request {
        self.plan.request()
    }
    pub fn approve(
        &self,
        policy: &Policy,
        now: u64,
        expires: u64,
        confirmed: bool,
    ) -> Result<StageReview, Error> {
        if now < self.verified.issued || expires > self.verified.expires {
            return Err(Error::Expired);
        }
        Ok(StageReview {
            inner: self.plan.approve(policy, now, expires, confirmed)?,
            expires,
        })
    }
    pub fn execute(
        self,
        trust: &TrustBook,
        scope: &Scope,
        entry: &Entry,
        review: StageReview,
        policy: &Policy,
        now: u64,
        mut current: impl FnMut() -> Option<u64>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<InstalledArtifact, Error> {
        self.verified.check(trust, scope, entry, now)?;
        let mut last = now;
        let expires = review.expires;
        let receipt = self.plan.execute(
            review.inner,
            policy,
            now,
            || {
                let Some(t) = current() else {
                    return false;
                };
                if t < last || t >= expires {
                    return false;
                }
                last = t;
                self.verified.check(trust, scope, entry, t).is_ok()
            },
            &mut cancelled,
        )?;
        if receipt.bytes() != self.verified.manifest.bytes
            || receipt.evidence() != self.verified.evidence
        {
            return Err(Error::Stale);
        }
        Ok(InstalledArtifact {
            verified: self.verified,
            receipt,
        })
    }
}
/// This receipt proves reviewed staging, not execution or physical OS
/// isolation. Rehash on each admission; no path returned to model/worker.
pub struct InstalledArtifact {
    verified: Verified,
    receipt: artifact::Receipt,
}
impl InstalledArtifact {
    pub fn manifest(&self) -> &Manifest {
        self.verified.manifest()
    }
    pub fn evidence(&self) -> Hash {
        self.verified.evidence()
    }
    pub(crate) fn private_source(&self) -> Result<std::path::PathBuf, Error> {
        Ok(self.receipt.private_source()?)
    }
    pub fn verify(
        &self,
        trust: &TrustBook,
        scope: &Scope,
        entry: &Entry,
        now: u64,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.verified.check(trust, scope, entry, now)?;
        if self.receipt.bytes() != self.verified.manifest.bytes
            || self.receipt.evidence() != self.evidence()
        {
            return Err(Error::Stale);
        }
        self.receipt.verify(scope, entry, cancelled)?;
        Ok(())
    }
}
