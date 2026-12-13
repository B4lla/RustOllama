//! Offline reference journal and catalogue. One cooperating Store lock; no
//! user authorization, runtime lease enforcement, downloads or deletion.
//! All historical references are retained. The plan is never a GC permit.
use super::{
    Error, Manifest, RECORD_MAX, Result, Store, digest, existing, publish, read_record, regular,
    require_id, tag_valid,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
};
use tempfile::NamedTempFile;

const VERSION: u32 = 1;
pub const MAX_EVENTS: usize = 4096;
pub const MAX_INVENTORY: usize = 4096;
pub const MAX_PAGE: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagVersion {
    pub generation: u64,
    pub manifest: String,
    pub rollback_to: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagView {
    pub tag: String,
    pub current: Option<String>,
    pub generation: u64,
    pub history: Vec<TagVersion>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    SetTag {
        tag: String,
        expected: Option<String>,
        manifest: String,
    },
    Rollback {
        tag: String,
        expected: String,
        to_generation: u64,
    },
    Pin {
        key: String,
        manifest: String,
    },
    Unpin {
        key: String,
        expected: String,
    },
    Hold {
        key: String,
        manifest: String,
    },
    Release {
        key: String,
        expected: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceEvent {
    pub version: u32,
    pub generation: u64,
    pub previous_sha256: Option<String>,
    pub change: Change,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceHead {
    pub generation: u64,
    pub sha256: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceReceipt {
    pub head: ReferenceHead,
    pub event: ReferenceEvent,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceSummary {
    pub head: ReferenceHead,
    pub tags: usize,
    pub pins: usize,
    pub holds: usize,
}
#[derive(Default)]
pub(crate) struct State {
    head: Option<String>,
    generation: u64,
    tags: BTreeMap<String, Vec<TagVersion>>,
    pins: BTreeMap<String, String>,
    holds: BTreeMap<String, String>,
    used_pins: BTreeSet<String>,
    used_holds: BTreeSet<String>,
    /// Even released/old references are kept for history and rollback.
    retained: BTreeSet<String>,
    events: Vec<ReferenceEvent>,
}
fn key_valid(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn require_key(k: &str) -> Result<()> {
    if key_valid(k) {
        Ok(())
    } else {
        Err(Error::InvalidId)
    }
}
fn tag_ok(k: &str) -> Result<()> {
    if tag_valid(k) {
        Ok(())
    } else {
        Err(Error::InvalidTag)
    }
}
fn event_name(g: u64) -> String {
    format!("{g:020}.json")
}
fn parse_name(name: &str) -> Result<u64> {
    let s = name.strip_suffix(".json").ok_or(Error::Integrity)?;
    if s.len() != 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Integrity);
    }
    let n = s.parse::<u64>().map_err(|_| Error::Integrity)?;
    if n == 0 || event_name(n) != name {
        return Err(Error::Integrity);
    }
    Ok(n)
}
fn bounded_names(dir: &std::path::Path, limit: usize) -> Result<Vec<String>> {
    if limit == 0 || limit > MAX_INVENTORY {
        return Err(Error::Limit);
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        if names.len() >= limit {
            return Err(Error::Limit);
        }
        let e = entry?;
        existing(&e.path())?;
        names.push(e.file_name().into_string().map_err(|_| Error::Integrity)?);
    }
    names.sort_unstable();
    Ok(names)
}
impl State {
    fn within_capacity(&self, generation: u64) -> bool {
        usize::try_from(generation)
            .ok()
            .and_then(|n| n.checked_add(self.pins.len()))
            .and_then(|n| n.checked_add(self.holds.len()))
            .is_some_and(|n| n <= MAX_EVENTS)
            && self.tags.len() <= MAX_INVENTORY
    }
    pub(crate) fn head(&self) -> ReferenceHead {
        ReferenceHead {
            generation: self.generation,
            sha256: self.head.clone(),
        }
    }
    pub(crate) fn current(&self, tag: &str) -> Option<&str> {
        self.tags
            .get(tag)
            .and_then(|h| h.last())
            .map(|v| v.manifest.as_str())
    }
    fn apply(&mut self, change: &Change, g: u64) -> Result<()> {
        match change {
            Change::SetTag {
                tag,
                expected,
                manifest,
            } => {
                tag_ok(tag)?;
                require_id(manifest)?;
                if self.current(tag) != expected.as_deref() {
                    return Err(Error::Stale);
                }
                if self.current(tag) == Some(manifest.as_str()) {
                    return Err(Error::State);
                }
                self.tags.entry(tag.clone()).or_default().push(TagVersion {
                    generation: g,
                    manifest: manifest.clone(),
                    rollback_to: None,
                });
                self.retained.insert(manifest.clone());
            }
            Change::Rollback {
                tag,
                expected,
                to_generation,
            } => {
                tag_ok(tag)?;
                require_id(expected)?;
                if self.current(tag) != Some(expected.as_str()) {
                    return Err(Error::Stale);
                }
                let h = self.tags.get_mut(tag).ok_or(Error::Missing)?;
                let target = h
                    .iter()
                    .find(|v| v.generation == *to_generation)
                    .ok_or(Error::Missing)?
                    .manifest
                    .clone();
                if target == *expected {
                    return Err(Error::State);
                }
                h.push(TagVersion {
                    generation: g,
                    manifest: target,
                    rollback_to: Some(*to_generation),
                });
            }
            Change::Pin { key, manifest } | Change::Hold { key, manifest } => {
                require_key(key)?;
                require_id(manifest)?;
                let (map, used) = if matches!(change, Change::Pin { .. }) {
                    (&mut self.pins, &mut self.used_pins)
                } else {
                    (&mut self.holds, &mut self.used_holds)
                };
                if !used.insert(key.clone()) {
                    return Err(Error::Exists);
                }
                map.insert(key.clone(), manifest.clone());
                self.retained.insert(manifest.clone());
            }
            Change::Unpin { key, expected } | Change::Release { key, expected } => {
                require_key(key)?;
                require_id(expected)?;
                let map = if matches!(change, Change::Unpin { .. }) {
                    &mut self.pins
                } else {
                    &mut self.holds
                };
                if map.get(key) != Some(expected) {
                    return Err(Error::Stale);
                }
                map.remove(key);
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceSnapshot {
    pub head: ReferenceHead,
    pub tags: BTreeMap<String, Vec<TagVersion>>,
    pub pins: BTreeMap<String, String>,
    pub holds: BTreeMap<String, String>,
    pub retained: BTreeSet<String>,
}
impl Store {
    pub fn reference_snapshot(&self) -> Result<ReferenceSnapshot> {
        let s = self.references()?;
        Ok(ReferenceSnapshot {
            head: s.head(),
            tags: s.tags,
            pins: s.pins,
            holds: s.holds,
            retained: s.retained,
        })
    }
    fn references(&self) -> Result<State> {
        let mut state = State::default();
        for name in bounded_names(&self.root.join("tags"), MAX_INVENTORY)? {
            let tag = name.strip_prefix("tag-").ok_or(Error::Integrity)?;
            tag_ok(tag)?;
            let id = String::from_utf8(read_record(&self.root.join("tags").join(&name))?)
                .map_err(|_| Error::Integrity)?;
            require_id(&id)?;
            self.inspect(&id)?;
            state.retained.insert(id.clone());
            state.tags.insert(
                tag.to_owned(),
                vec![TagVersion {
                    generation: 0,
                    manifest: id,
                    rollback_to: None,
                }],
            );
        }
        // Bind the entire legacy baseline, not just the tag being edited.
        // Old binaries may still write files, but that invalidates replay
        // rather than silently shadowing journal references.
        if !state.tags.is_empty() {
            state.head = Some(digest(&serde_json::to_vec(&(
                "rust-ai-model-reference-baseline-v1",
                &state.tags,
            ))?));
        }
        let names = bounded_names(&self.root.join("references"), MAX_EVENTS)?;
        for name in names {
            let g = parse_name(&name)?;
            if state.generation.checked_add(1) != Some(g) {
                return Err(Error::Integrity);
            }
            let bytes = read_record(&self.root.join("references").join(&name))?;
            let event: ReferenceEvent = serde_json::from_slice(&bytes)?;
            if event.version != VERSION
                || event.generation != g
                || event.previous_sha256 != state.head
            {
                return Err(Error::Integrity);
            }
            state
                .apply(&event.change, g)
                .map_err(|_| Error::Integrity)?;
            if !state.within_capacity(g) {
                return Err(Error::Integrity);
            }
            state.head = Some(digest(&bytes));
            state.generation = g;
            state.events.push(event);
        }
        for id in &state.retained {
            self.inspect(id)?;
        }
        Ok(state)
    }
    pub fn reference_summary(&self) -> Result<ReferenceSummary> {
        let s = self.references()?;
        Ok(ReferenceSummary {
            head: s.head(),
            tags: s.tags.len(),
            pins: s.pins.len(),
            holds: s.holds.len(),
        })
    }
    pub fn catalog_tag(&self, tag: &str) -> Result<Option<TagView>> {
        tag_ok(tag)?;
        let mut s = self.references()?;
        Ok(s.tags.remove(tag).map(|h| TagView {
            tag: tag.into(),
            current: h.last().map(|v| v.manifest.clone()),
            generation: h.last().map_or(0, |v| v.generation),
            history: h,
        }))
    }
    pub fn reference_events(
        &self,
        expected: &ReferenceHead,
        after: u64,
        limit: usize,
    ) -> Result<Vec<ReferenceEvent>> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        let s = self.references()?;
        if &s.head() != expected || after > expected.generation {
            return Err(Error::Stale);
        }
        Ok(s.events
            .into_iter()
            .filter(|e| e.generation > after)
            .take(limit)
            .collect())
    }
    /// Append exactly one event, with optimistic head and target checks. Verify
    /// the target blob before making a new reference; no file is overwritten.
    /// Release is only a host assertion, not proof a worker has stopped.
    pub fn change_reference(
        &self,
        expected: &ReferenceHead,
        change: Change,
    ) -> Result<ReferenceReceipt> {
        let mut s = self.references()?;
        if &s.head() != expected {
            return Err(Error::Stale);
        }
        if s.events.len() >= MAX_EVENTS {
            return Err(Error::Limit);
        }
        let generation = s.generation.checked_add(1).ok_or(Error::Limit)?;
        s.apply(&change, generation)?;
        // Reserve a future release event for every active hold/pin; hitting
        // the admission cap cannot consume the release allowance.
        if !s.within_capacity(generation) {
            return Err(Error::Limit);
        }
        let target = match &change {
            Change::SetTag { manifest, .. }
            | Change::Pin { manifest, .. }
            | Change::Hold { manifest, .. } => Some(manifest.as_str()),
            Change::Rollback { tag, .. } => s.current(tag),
            _ => None,
        };
        if let Some(id) = target {
            self.verify(id)?;
        }
        let event = ReferenceEvent {
            version: VERSION,
            generation,
            previous_sha256: expected.sha256.clone(),
            change,
        };
        let bytes = serde_json::to_vec(&event)?;
        if bytes.len() as u64 > RECORD_MAX {
            return Err(Error::Limit);
        }
        let mut temp = NamedTempFile::new_in(self.root.join("staging"))?;
        temp.write_all(&bytes)?;
        publish(
            temp,
            &self.root.join("references").join(event_name(generation)),
        )?;
        Ok(ReferenceReceipt {
            head: ReferenceHead {
                generation,
                sha256: Some(digest(&bytes)),
            },
            event,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BlobObservation {
    PresentSizeMatches,
    Missing,
    SizeMismatch,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogRow {
    pub manifest_sha256: String,
    pub manifest: Manifest,
    pub observation: BlobObservation,
    pub current_tags: Vec<String>,
    pub pinned: bool,
    pub held: bool,
    pub retained_history: bool,
    pub hash_verified: bool,
    pub runtime_validated: bool,
}
#[derive(Debug, Clone, Default)]
pub struct CatalogFilter {
    pub architecture: Option<String>,
    pub pinned_only: bool,
    pub tagged_only: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogPage {
    pub head: ReferenceHead,
    pub rows: Vec<CatalogRow>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlobRow {
    pub sha256: String,
    pub bytes: u64,
    pub manifest_count: usize,
    pub referenced: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    pub head: ReferenceHead,
    pub blobs: Vec<BlobRow>,
    pub manifests: usize,
    pub committed_blob_bytes: u64,
    pub staging_bytes: u64,
    pub orphan_blob_bytes: u64,
    pub missing_or_mismatched_manifests: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupPreview {
    pub head: ReferenceHead,
    pub orphan_blobs: Vec<BlobRow>,
    pub unreferenced_manifests: Vec<String>,
    pub deletion_authorized: bool,
}
impl Store {
    fn manifest_ids(&self) -> Result<Vec<String>> {
        let names = bounded_names(&self.root.join("manifests"), MAX_INVENTORY)?;
        for id in &names {
            require_id(id)?;
        }
        Ok(names)
    }
    fn observe_blob(&self, m: &Manifest) -> Result<BlobObservation> {
        Ok(match regular(&self.blob(&m.blob_sha256)?)? {
            None => BlobObservation::Missing,
            Some(meta) if meta.len() != m.bytes => BlobObservation::SizeMismatch,
            Some(_) => BlobObservation::PresentSizeMatches,
        })
    }
    /// Metadata-only listing. No GB-scale hashing, no inferred license or
    /// runtime compatibility. Stable lexicographic pages within a locked store.
    pub fn catalog_page(
        &self,
        expected: &ReferenceHead,
        filter: &CatalogFilter,
        after: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage> {
        if limit == 0
            || limit > MAX_PAGE
            || filter
                .architecture
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 4096)
        {
            return Err(Error::Limit);
        }
        if let Some(id) = after {
            require_id(id)?;
        }
        let s = self.references()?;
        if &s.head() != expected {
            return Err(Error::Stale);
        }
        let mut rows = Vec::new();
        for id in self
            .manifest_ids()?
            .into_iter()
            .filter(|id| after.is_none_or(|a| id.as_str() > a))
        {
            let manifest = self.inspect(&id)?;
            if filter
                .architecture
                .as_ref()
                .is_some_and(|a| manifest.metadata.architecture.as_ref() != Some(a))
            {
                continue;
            }
            let current_tags: Vec<_> = s
                .tags
                .iter()
                .filter(|(_, h)| h.last().is_some_and(|v| v.manifest == id))
                .map(|(tag, _)| tag.clone())
                .collect();
            let pinned = s.pins.values().any(|v| v == &id);
            let held = s.holds.values().any(|v| v == &id);
            if (filter.pinned_only && !pinned) || (filter.tagged_only && current_tags.is_empty()) {
                continue;
            }
            rows.push(CatalogRow {
                observation: self.observe_blob(&manifest)?,
                manifest_sha256: id.clone(),
                manifest,
                current_tags,
                pinned,
                held,
                retained_history: s.retained.contains(&id),
                hash_verified: false,
                runtime_validated: false,
            });
            if rows.len() > limit {
                break;
            }
        }
        let next = if rows.len() > limit {
            let _ = rows.pop();
            rows.last().map(|r| r.manifest_sha256.clone())
        } else {
            None
        };
        Ok(CatalogPage {
            head: s.head(),
            rows,
            next,
        })
    }
    /// Count all committed bytes and staging files once. Missing or malformed
    /// references fail closed. No integrity claim based on filename or size.
    pub fn inventory(&self) -> Result<Inventory> {
        let s = self.references()?;
        let ids = self.manifest_ids()?;
        let mut refs: BTreeMap<String, (usize, bool)> = BTreeMap::new();
        let mut bad = Vec::new();
        for id in &ids {
            let m = self.inspect(id)?;
            let e = refs.entry(m.blob_sha256.clone()).or_default();
            e.0 += 1;
            e.1 |= s.retained.contains(id);
            if self.observe_blob(&m)? != BlobObservation::PresentSizeMatches {
                bad.push(id.clone());
            }
        }
        let mut blobs = Vec::new();
        let mut total = 0_u64;
        let mut orphan = 0_u64;
        for id in bounded_names(&self.root.join("blobs"), MAX_INVENTORY)? {
            require_id(&id)?;
            let bytes = existing(&self.blob(&id)?)?.len();
            total = total.checked_add(bytes).ok_or(Error::Limit)?;
            let (manifest_count, referenced) = refs.get(&id).copied().unwrap_or_default();
            if manifest_count == 0 {
                orphan = orphan.checked_add(bytes).ok_or(Error::Limit)?;
            }
            blobs.push(BlobRow {
                sha256: id,
                bytes,
                manifest_count,
                referenced,
            });
        }
        let mut staging_bytes = 0_u64;
        for n in bounded_names(&self.root.join("staging"), MAX_INVENTORY)? {
            staging_bytes = staging_bytes
                .checked_add(existing(&self.root.join("staging").join(n))?.len())
                .ok_or(Error::Limit)?;
        }
        Ok(Inventory {
            head: s.head(),
            blobs,
            manifests: ids.len(),
            committed_blob_bytes: total,
            staging_bytes,
            orphan_blob_bytes: orphan,
            missing_or_mismatched_manifests: bad,
        })
    }
    /// Candidate inspection only. Every manifest still protects its blob;
    /// all historical references protect manifests. No grace clock, GC, or
    /// deletion authority; corrupt inventory refuses to propose candidates.
    pub fn cleanup_preview(&self) -> Result<CleanupPreview> {
        let inventory = self.inventory()?;
        if !inventory.missing_or_mismatched_manifests.is_empty() {
            return Err(Error::Integrity);
        }
        let s = self.references()?;
        let unreferenced_manifests = self
            .manifest_ids()?
            .into_iter()
            .filter(|id| !s.retained.contains(id))
            .collect();
        Ok(CleanupPreview {
            head: inventory.head,
            orphan_blobs: inventory
                .blobs
                .into_iter()
                .filter(|b| b.manifest_count == 0)
                .collect(),
            unreferenced_manifests,
            deletion_authorized: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_capacity_is_reserved() {
        let mut s = State::default();
        let id = "a".repeat(64);
        s.apply(
            &Change::Hold {
                key: "h".into(),
                manifest: id.clone(),
            },
            1,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(s.within_capacity((MAX_EVENTS - 1) as u64));
        assert!(!s.within_capacity(MAX_EVENTS as u64));
        s.apply(
            &Change::Release {
                key: "h".into(),
                expected: id,
            },
            MAX_EVENTS as u64,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(s.within_capacity(MAX_EVENTS as u64));
    }
}

/// Exact legacy baseline and raw event records. Preserve the hash chain,
/// including released pin/hold identities; do not reconstruct it from a
/// summary that has lost historical identities.
#[cfg(feature = "shared-cas-lab")]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CatalogSeed {
    initial_tags: BTreeMap<String, Vec<TagVersion>>,
    events: Vec<String>,
}
#[cfg(feature = "shared-cas-lab")]
impl Store {
    pub(crate) fn catalog_seed(&self) -> Result<CatalogSeed> {
        let state = self.references()?;
        let initial_tags = state
            .tags
            .iter()
            .filter_map(|(tag, versions)| {
                versions
                    .first()
                    .filter(|v| v.generation == 0)
                    .map(|v| (tag.clone(), vec![v.clone()]))
            })
            .collect();
        let mut events = Vec::new();
        for event in &state.events {
            let raw = read_record(
                &self
                    .root
                    .join("references")
                    .join(event_name(event.generation)),
            )?;
            events.push(String::from_utf8(raw).map_err(|_| Error::Integrity)?);
        }
        let seed = CatalogSeed {
            initial_tags,
            events,
        };
        if State::from_catalog_seed(&seed)?.catalog_snapshot() != state.catalog_snapshot() {
            return Err(Error::Integrity);
        }
        Ok(seed)
    }
}
#[cfg(feature = "shared-cas-lab")]
impl State {
    pub(crate) fn from_catalog_seed(seed: &CatalogSeed) -> Result<Self> {
        if seed.initial_tags.len() > MAX_INVENTORY || seed.events.len() > MAX_EVENTS {
            return Err(Error::Limit);
        }
        let mut state = Self::default();
        for (tag, versions) in &seed.initial_tags {
            tag_ok(tag)?;
            let [v] = versions.as_slice() else {
                return Err(Error::Integrity);
            };
            require_id(&v.manifest)?;
            if v.generation != 0 || v.rollback_to.is_some() {
                return Err(Error::Integrity);
            }
            state.retained.insert(v.manifest.clone());
            state.tags.insert(tag.clone(), versions.clone());
        }
        if !state.tags.is_empty() {
            state.head = Some(digest(&serde_json::to_vec(&(
                "rust-ai-model-reference-baseline-v1",
                &state.tags,
            ))?));
        }
        for raw in &seed.events {
            state.replay_catalog_event(raw)?;
        }
        Ok(state)
    }
    pub(crate) fn replay_catalog_event(&mut self, raw: &str) -> Result<()> {
        if raw.len() as u64 > RECORD_MAX || self.events.len() >= MAX_EVENTS {
            return Err(Error::Limit);
        }
        let event: ReferenceEvent = serde_json::from_str(raw)?;
        if event.version != VERSION
            || self.generation.checked_add(1) != Some(event.generation)
            || event.previous_sha256 != self.head
        {
            return Err(Error::Integrity);
        }
        self.apply(&event.change, event.generation)?;
        if !self.within_capacity(event.generation) {
            return Err(Error::Limit);
        }
        self.head = Some(digest(raw.as_bytes()));
        self.generation = event.generation;
        self.events.push(event);
        Ok(())
    }
    pub(crate) fn catalog_snapshot(&self) -> ReferenceSnapshot {
        ReferenceSnapshot {
            head: self.head(),
            tags: self.tags.clone(),
            pins: self.pins.clone(),
            holds: self.holds.clone(),
            retained: self.retained.clone(),
        }
    }
    pub(crate) fn catalog_identity_used(&self, key: &str, pin: bool) -> bool {
        if pin {
            self.used_pins.contains(key)
        } else {
            self.used_holds.contains(key)
        }
    }
    pub(crate) fn catalog_events(&self, after: u64, limit: usize) -> Vec<ReferenceEvent> {
        self.events
            .iter()
            .filter(|e| e.generation > after)
            .take(limit)
            .cloned()
            .collect()
    }
    pub(crate) fn append_catalog_event(&mut self, change: Change) -> Result<String> {
        let generation = self.generation.checked_add(1).ok_or(Error::Limit)?;
        let raw = serde_json::to_string(&ReferenceEvent {
            version: VERSION,
            generation,
            previous_sha256: self.head.clone(),
            change,
        })?;
        self.replay_catalog_event(&raw)?;
        Ok(raw)
    }
}
