//! F17a versioned offline catalog. Import/cache is inert; no DNS, OAuth,
//! package download or execution. Provenance supplied by an authenticated
//! host is not inferred from a registry listing or a digest.
use crate::connectors::{ConnectorManager, Manifest, Transport};
use crate::{Action, Approval, Decision, Policy, Request, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub mod custom;
pub mod initial;
pub mod remote_manifest;
pub type Hash = [u8; 32];
const MAX_JSON: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
const MAX_INSTALLS: usize = 256;
const MAX_PAGE: usize = 100;
const MAX_TTL: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_REVIEW: u64 = 5 * 60 * 1000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Capacity,
    Stale,
    Denied,
    Missing,
    Duplicate,
    Expired,
    Clock,
    Parse,
    Manager,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Curated,
    Registry,
    Imported,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    RemoteHttp,
    LocalStdio,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    ReadOnly,
    MayWrite,
    Destructive,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub id: String,
    pub version: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub key: Key,
    pub publisher: String,
    pub license: String,
    pub source: Origin,
    pub homepage: Option<String>,
    pub endpoint: Option<String>,
    pub channel: Channel,
    pub risk: Risk,
    pub protocol: String,
    pub artifact_sha256: Option<Hash>,
    pub manifest_sha256: Hash,
    pub capabilities: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u16,
    entries: Vec<Entry>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Unverified,
    PublisherReviewed,
    SignatureVerified,
    OperatorReviewed,
}
/// Exact entry evidence. SignatureVerified is a host attestation, not a
/// signature verifier. Never take this from the imported JSON.
#[derive(Debug, Clone)]
pub struct Evidence {
    pub key: Key,
    pub entry_digest: Hash,
    pub trust: Trust,
    pub evidence: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Expired,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub entry: Entry,
    pub digest: Hash,
    pub trust: Trust,
    pub freshness: Freshness,
}
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub query: Option<String>,
    pub origin: Option<Origin>,
    pub channel: Option<Channel>,
    pub risk: Option<Risk>,
    pub reviewed_only: bool,
    pub installed_only: bool,
}
#[derive(Debug, Clone)]
pub struct Cursor {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    filter: Hash,
    after: Key,
}
#[derive(Debug)]
pub struct Page {
    pub cards: Vec<Card>,
    pub next: Option<Cursor>,
    pub total: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub key: Key,
    pub digest: Hash,
    pub manifest: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Install,
    Update,
    Rollback,
    Remove,
}
/// Local metadata change only; no package installation or removal.
pub struct Change {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    op: Operation,
    previous: Option<Installed>,
    next: Option<Installed>,
    entry: Option<Entry>,
    request: Request,
}
pub struct Review {
    approval: Approval,
    expires: u64,
}
/// Linear catalog authorization consumed before durable effects.
/// Verified durable metadata, not a publisher review or credential grant.
pub struct RemoteInstallation {
    pub head: crate::installation_journal::Head,
    pub entry: Entry,
    pub history: Vec<(Installed, Entry)>,
}
pub struct RemoteCommitPermit {
    change: Change,
    expires:u64,
}
impl Change {
    pub fn operation(&self) -> Operation {
        self.op
    }
    pub fn previous(&self) -> Option<&Installed> {
        self.previous.as_ref()
    }
    pub fn next(&self) -> Option<&Installed> {
        self.next.as_ref()
    }
    pub fn entry(&self) -> Option<&Entry> {
        self.entry.as_ref()
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn approve(
        &self,
        policy: &Policy,
        now: u64,
        expires: u64,
        confirmed: bool,
    ) -> Result<Review, Error> {
        if !confirmed || policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        if expires
            .checked_sub(now)
            .is_none_or(|n| n == 0 || n > MAX_REVIEW)
        {
            return Err(Error::Expired);
        }
        Ok(Review {
            approval: policy
                .approve(&self.request, now, expires)
                .map_err(|_| Error::Denied)?,
            expires,
        })
    }
}
pub struct Catalog {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    observed: u64,
    expires: u64,
    entries: BTreeMap<Key, (Entry, Hash, Trust)>,
    installed: BTreeMap<String, Installed>,
    history: BTreeMap<String, Vec<Installed>>,
}
fn digest(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
pub(super) fn part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
/// Narrow metadata-only HTTPS grammar: no query, fragment, credentials,
/// non-default ports or encoded path. Not DNS validation or egress authority.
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
    part(&e.key.id)
        && part(&e.key.version)
        && text(&e.publisher, 128)
        && text(&e.license, 128)
        && part(&e.protocol)
        && e.manifest_sha256 != [0; 32]
        && e.homepage.as_deref().is_none_or(url)
        && match e.channel {
            Channel::RemoteHttp => {
                e.endpoint.as_deref().is_some_and(url) && e.artifact_sha256.is_none()
            }
            Channel::LocalStdio => {
                e.endpoint.is_none() && e.artifact_sha256.is_some_and(|h| h != [0; 32])
            }
        }
        && e.capabilities.len() <= 32
        && e.capabilities.iter().all(|s| part(s))
        && e.capabilities.iter().collect::<BTreeSet<_>>().len() == e.capabilities.len()
}
/// Canonical digest of typed entry, not a signature or artifact verification.
pub fn entry_digest(e: &Entry) -> Result<Hash, Error> {
    if !valid(e) {
        return Err(Error::Invalid);
    }
    Ok(digest(&serde_json::to_vec(e).map_err(|_| Error::Parse)?))
}
pub fn encode(entries: Vec<Entry>) -> Result<Vec<u8>, Error> {
    if entries.len() > MAX_ENTRIES {
        return Err(Error::Capacity);
    }
    let mut keys = BTreeSet::new();
    for e in &entries {
        if !valid(e) {
            return Err(Error::Invalid);
        }
        if !keys.insert(&e.key) {
            return Err(Error::Duplicate);
        }
    }
    let mut entries = entries;
    entries.sort_by(|a, b| a.key.cmp(&b.key));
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
impl Catalog {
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
            entries: BTreeMap::new(),
            installed: BTreeMap::new(),
            history: BTreeMap::new(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn check(&self, scope: &Scope, expected: u64, now: u64) -> Result<(), Error> {
        if scope != &self.scope {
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
    fn next(&self) -> Result<u64, Error> {
        self.revision.checked_add(1).ok_or(Error::Capacity)
    }
    /// Atomic replacement from verified cache bytes. TTL is measured by the
    /// host clock; expiry is visible offline, never an install permission.
    /// No auto-trust from JSON, unknown fields rejected, no credential slots.
    pub fn load(
        &mut self,
        scope: &Scope,
        expected: u64,
        bytes: &[u8],
        expected_digest: Hash,
        evidence: &[Evidence],
        now: u64,
        expires: u64,
    ) -> Result<u64, Error> {
        self.check(scope, expected, now)?;
        self.load_inner(
            scope,
            expected,
            bytes,
            expected_digest,
            evidence,
            now,
            now,
            expires,
        )
    }
    /// Reopen an offline cache without granting freshness or trust. The
    /// acquisition time/expiry must come from the verified stored envelope.
    pub fn restore_offline(
        &mut self,
        scope: &Scope,
        expected: u64,
        bytes: &[u8],
        expected_digest: Hash,
        fetched: u64,
        expires: u64,
        now: u64,
    ) -> Result<u64, Error> {
        if fetched > now {
            return Err(Error::Clock);
        }
        self.load_inner(
            scope,
            expected,
            bytes,
            expected_digest,
            &[],
            now,
            fetched,
            expires,
        )
    }
    fn load_inner(
        &mut self,
        scope: &Scope,
        expected: u64,
        bytes: &[u8],
        expected_digest: Hash,
        evidence: &[Evidence],
        now: u64,
        fetched: u64,
        expires: u64,
    ) -> Result<u64, Error> {
        self.check(scope, expected, now)?;
        if bytes.len() > MAX_JSON || evidence.len() > MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        if digest(bytes) != expected_digest {
            return Err(Error::Stale);
        }
        if expires
            .checked_sub(fetched)
            .is_none_or(|n| n == 0 || n > MAX_TTL)
        {
            return Err(Error::Expired);
        }
        let wire: Wire = serde_json::from_slice(bytes).map_err(|_| Error::Parse)?;
        if wire.version != 1 {
            return Err(Error::Invalid);
        }
        if wire.entries.len() > MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        let mut proofs = BTreeMap::new();
        for p in evidence {
            if matches!(p.trust, Trust::Unverified | Trust::OperatorReviewed)
                || p.evidence == [0; 32]
                || proofs.insert(p.key.clone(), p).is_some()
            {
                return Err(Error::Invalid);
            }
        }
        let mut entries = BTreeMap::new();
        for e in wire.entries {
            let d = entry_digest(&e)?;
            let trust = match proofs.remove(&e.key) {
                None => Trust::Unverified,
                Some(p) if p.entry_digest == d => p.trust,
                _ => return Err(Error::Stale),
            };
            if entries.insert(e.key.clone(), (e, d, trust)).is_some() {
                return Err(Error::Duplicate);
            }
        }
        if !proofs.is_empty() {
            return Err(Error::Invalid);
        }
        let next = self.next()?;
        self.entries = entries;
        self.expires = expires;
        self.observed = now;
        self.revision = next;
        Ok(next)
    }
    /// Export inert metadata only, without trust evidence or installed state.
    /// Host must store cache with owner ACL and authoritative digest/TTL.
    pub fn cache_bytes(&self, scope: &Scope, expected: u64) -> Result<Vec<u8>, Error> {
        self.check(scope, expected, self.observed)?;
        encode(self.entries.values().map(|(e, _, _)| e.clone()).collect())
    }
    fn filter_hash(f: &Filter) -> Result<Hash, Error> {
        if f.query
            .as_ref()
            .is_some_and(|q| q.len() > 128 || q.chars().any(char::is_control))
        {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"f17-filter-v1");
        field(
            &mut h,
            f.query
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_bytes(),
        );
        h.update([
            f.origin.map_or(0, |x| x as u8 + 1),
            f.channel.map_or(0, |x| x as u8 + 1),
            f.risk.map_or(0, |x| x as u8 + 1),
            u8::from(f.reviewed_only),
            u8::from(f.installed_only),
        ]);
        Ok(h.finalize().into())
    }
    pub fn page(
        &mut self,
        scope: &Scope,
        expected: u64,
        f: &Filter,
        cursor: Option<&Cursor>,
        limit: usize,
        now: u64,
    ) -> Result<Page, Error> {
        self.check(scope, expected, now)?;
        if !(1..=MAX_PAGE).contains(&limit) {
            return Err(Error::Capacity);
        }
        let filter = Self::filter_hash(f)?;
        if cursor.is_some_and(|c| {
            c.scope != *scope
                || c.epoch != self.epoch
                || c.revision != expected
                || c.filter != filter
        }) {
            return Err(Error::Stale);
        }
        let needle = f.query.as_deref().unwrap_or("").to_ascii_lowercase();
        let freshness = if now >= self.expires {
            Freshness::Expired
        } else {
            Freshness::Fresh
        };
        let mut cards = Vec::new();
        let mut total = 0;
        let mut more = false;
        for (k, (e, d, t)) in &self.entries {
            if f.origin.is_some_and(|x| x != e.source)
                || f.channel.is_some_and(|x| x != e.channel)
                || f.risk.is_some_and(|x| x != e.risk)
                || (f.reviewed_only && *t == Trust::Unverified)
                || (f.installed_only
                    && !self
                        .installed
                        .get(&k.id)
                        .is_some_and(|i| i.key == *k && i.digest == *d))
                || (!needle.is_empty()
                    && ![&e.key.id, &e.publisher, &e.key.version]
                        .iter()
                        .any(|s| s.to_ascii_lowercase().contains(&needle)))
            {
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
                trust: *t,
                freshness,
            });
        }
        let next = if more {
            cards.last().map(|c| Cursor {
                scope: scope.clone(),
                epoch: self.epoch,
                revision: expected,
                filter,
                after: c.entry.key.clone(),
            })
        } else {
            None
        };
        self.observed = now;
        Ok(Page { cards, next, total })
    }
    /// Apply a complete bounded Registry search and explicitly reviewed
    /// records. Never remove unobserved versions or replace curated/imported
    /// entries. Invalidate connections for observed stale installed versions.
    pub fn reconcile_registry(
        &mut self,
        scope: &Scope,
        expected: u64,
        snapshot: &crate::registry_sync::Snapshot,
        reviewed: Vec<crate::registry_sync::ReviewedRemote>,
        manager: &mut ConnectorManager,
        now: u64,
    ) -> Result<u64, Error> {
        use crate::registry_sync::Status;
        self.check(scope, expected, now)?;
        snapshot.check(scope, now).map_err(|_| Error::Stale)?;
        if manager.scope() != scope || reviewed.len() > MAX_ENTRIES {
            return Err(Error::Denied);
        }
        let mut next_entries = self.entries.clone();
        let mut affected = BTreeSet::new();
        // An observed registry version must be re-reviewed if it is
        // changed, withdrawn, unknown, or no longer a simple endpoint.
        // Conservatively withdraw old review of every observed version.
        for record in snapshot.records(scope).map_err(|_| Error::Denied)? {
            let key = Key {
                id: record.connector_id(),
                version: record.key.version.clone(),
            };
            if next_entries
                .get(&key)
                .is_some_and(|(e, _, _)| e.source == Origin::Registry)
            {
                next_entries.remove(&key);
                if self.installed.get(&key.id).is_some_and(|i| i.key == key) {
                    affected.insert(key.id.clone());
                }
            }
            if record.status != Status::Active
                && self.installed.get(&key.id).is_some_and(|i| i.key == key)
            {
                affected.insert(key.id);
            }
        }
        let mut seen = BTreeSet::new();
        for review in reviewed {
            if review.snapshot != snapshot.digest()
                || review.evidence == [0; 32]
                || entry_digest(&review.entry)? != review.digest
                || !seen.insert(review.entry.key.clone())
                || next_entries.contains_key(&review.entry.key)
            {
                return Err(Error::Stale);
            }
            let key = review.entry.key.clone();
            next_entries.insert(key, (review.entry, review.digest, Trust::PublisherReviewed));
        }
        if next_entries.len() > MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        let next = self.next()?;
        // Never extend a pre-existing catalog TTL based on a partial search.
        let expires = if self.entries.is_empty() {
            snapshot.expires()
        } else {
            self.expires.min(snapshot.expires())
        };
        manager
            .invalidate_connectors(&affected)
            .map_err(|_| Error::Manager)?;
        self.entries = next_entries;
        self.expires = expires;
        self.revision = next;
        self.observed = now;
        Ok(next)
    }
    /// Rebuild into a fresh manager and catalog. Previously reviewed
    /// history is visible, but not silently promoted to live cache trust.
    pub fn restore_remote_installations(&mut self,scope:&Scope,expected:u64,manager:&mut ConnectorManager,
        records:Vec<RemoteInstallation>,now:u64,host_authorized:bool)->Result<u64,Error>{
        self.check(scope,expected,now)?;
        if !host_authorized||manager.scope()!=scope||!self.installed.is_empty()||!self.history.is_empty()
            ||manager.installed().next().is_some()||records.len()>MAX_INSTALLS{return Err(Error::Denied);}
        let mut installed=BTreeMap::new();
        let mut history=BTreeMap::new();
        let mut entries=self.entries.clone();
        let mut manifests=Vec::new();
        for r in records{
            let h=&r.head;
            let v=h.active.as_ref().ok_or(Error::Invalid)?;
            if h.retired||h.revision==0||h.activation==0||v.revision==0||v.revision>h.revision
                ||h.installation!=r.entry.key.id||v.installed.key!=r.entry.key
                ||v.installed.manifest!=r.entry.manifest_sha256||v.installed.digest!=entry_digest(&r.entry)?
                ||r.entry.channel!=Channel::RemoteHttp||r.history.len()>16{return Err(Error::Invalid);}
            if installed.insert(h.installation.clone(),v.installed.clone()).is_some(){return Err(Error::Duplicate);}
            let mut seen=BTreeSet::new();
            let mut inactive=Vec::new();
            for (old,entry) in r.history{
                if old.key.id!=h.installation||old.key==v.installed.key||old.key!=entry.key
                    ||entry.channel!=Channel::RemoteHttp||entry_digest(&entry)?!=old.digest
                    ||entry.manifest_sha256!=old.manifest||!seen.insert(old.key.clone()){return Err(Error::Invalid);}
                remote_manifest::bytes(&entry)?;
                entries.entry(old.key.clone()).or_insert((entry,old.digest,Trust::Unverified));
                inactive.push(old);
            }
            remote_manifest::bytes(&r.entry)?;
            history.insert(h.installation.clone(),inactive);
            manifests.push(Manifest{connector:h.installation.clone(),version:r.entry.key.version.clone(),
                manifest_sha256:r.entry.manifest_sha256,transport:Transport::RemoteHttp});
            // Only fill missing cards; never replace a newer registry
            // observation or infer review/trust from installed bytes.
            entries.entry(r.entry.key.clone()).or_insert((r.entry,v.installed.digest,Trust::Unverified));
        }
        if entries.len()>MAX_ENTRIES{return Err(Error::Capacity);}
        let next=self.next()?;
        manager.restore_remote_manifests(manifests).map_err(|_|Error::Manager)?;
        self.installed=installed;self.history=history;self.entries=entries;
        self.revision=next;self.observed=now;Ok(next)
    }
    pub fn installed(&self, scope: &Scope) -> Result<Vec<Installed>, Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        Ok(self.installed.values().cloned().collect())
    }
    /// Prepare a metadata install/update/rollback/removal. Unreviewed entries
    /// never install; local stdio additionally needs signature attestation,
    /// but this still registers metadata only and never launches a process.
    pub fn prepare(
        &mut self,
        scope: &Scope,
        expected: u64,
        op: Operation,
        key: &Key,
        nonce: Hash,
        now: u64,
    ) -> Result<Change, Error> {
        self.check(scope, expected, now)?;
        if nonce == [0; 32] {
            return Err(Error::Invalid);
        }
        let previous = self.installed.get(&key.id).cloned();
        let (entry, next) = if op == Operation::Remove {
            if previous.as_ref().is_none_or(|p| p.key != *key) {
                return Err(Error::Missing);
            }
            (None, None)
        } else {
            if now >= self.expires {
                return Err(Error::Expired);
            }
            let (e, d, trust) = self.entries.get(key).ok_or(Error::Missing)?;
            if *trust == Trust::Unverified
                || (e.channel == Channel::LocalStdio && *trust != Trust::SignatureVerified)
            {
                return Err(Error::Denied);
            }
            let n = Installed {
                key: key.clone(),
                digest: *d,
                manifest: e.manifest_sha256,
            };
            match op {
                Operation::Install if previous.is_none() => {
                    if self.installed.len() >= MAX_INSTALLS {
                        return Err(Error::Capacity);
                    }
                }
                Operation::Update
                    if previous
                        .as_ref()
                        .is_some_and(|p| p != &n && p.key.version != n.key.version) => {}
                Operation::Rollback
                    if previous.as_ref().is_some_and(|p| p != &n)
                        && self.history.get(&key.id).is_some_and(|h| h.contains(&n)) => {}
                _ => return Err(Error::Invalid),
            }
            (Some(e.clone()), Some(n))
        };
        let mut h = Sha256::new();
        h.update(b"f17-install-review-v1");
        h.update(self.epoch);
        h.update(expected.to_le_bytes());
        h.update([op as u8]);
        h.update(nonce);
        for id in [
            scope.owner.as_str(),
            scope.workspace.as_str(),
            scope.project.as_ref().map_or("", |p| p.as_str()),
            scope.conversation.as_ref().map_or("", |c| c.as_str()),
        ] {
            field(&mut h, id.as_bytes());
        }
        for v in [&previous, &next] {
            if let Some(i) = v {
                h.update([1]);
                field(&mut h, i.key.id.as_bytes());
                field(&mut h, i.key.version.as_bytes());
                h.update(i.digest);
                h.update(i.manifest);
            } else {
                h.update([0]);
            }
        }
        let request = Request {
            scope: scope.clone(),
            action: if op == Operation::Remove {
                Action::Delete
            } else {
                Action::Install
            },
            fingerprint: h.finalize().into(),
        };
        self.observed = now;
        Ok(Change {
            scope: scope.clone(),
            epoch: self.epoch,
            revision: expected,
            op,
            previous,
            next,
            entry,
            request,
        })
    }
    /// Consume the catalog review for an inert CAS stage only. The activation
    /// path still needs its own live approvals and resident credential fence.
    fn check_remote_change(&self,scope:&Scope,change:&Change,manager:&ConnectorManager,
        now:u64,deadline:u64)->Result<(),Error>{
        self.check(scope,change.revision,now)?;
        if manager.scope()!=scope||&change.scope!=scope||change.epoch!=self.epoch
            ||scope.conversation.is_none(){
            return Err(Error::Denied);
        }
        if now>=deadline|| (change.op!=Operation::Remove&&(now>=self.expires||deadline>self.expires)){
            return Err(Error::Expired);
        }
        let id=&change.previous().or(change.next()).ok_or(Error::Invalid)?.key.id;
        match (change.entry(),change.next()){
            (Some(entry),Some(next))=>{
                remote_manifest::bytes(entry)?;
                let (current,digest,trust)=self.entries.get(&next.key).ok_or(Error::Stale)?;
                if current!=entry||*digest!=next.digest||*trust==Trust::Unverified||entry_digest(entry)?!=next.digest{
                    return Err(Error::Stale);
                }
            }
            (None,None) if change.op==Operation::Remove=>{},
            _=>return Err(Error::Invalid),
        }
        if self.installed.get(id)!=change.previous(){return Err(Error::Stale);}
        let live=manager.installed().find(|m|&m.connector==id);
        if match (change.previous(),live){
            (None,None)=>false,
            (Some(p),Some(m))=>p.key.version!=m.version||p.manifest!=m.manifest_sha256
                ||m.transport!=Transport::RemoteHttp,
            _=>true,
        }{return Err(Error::Stale);}
        self.next()?;
        Ok(())
    }
    pub fn authorize_manifest_stage(&self,scope:&Scope,change:&Change,review:Review,
        manager:&ConnectorManager,policy:&Policy,now:u64,deadline:u64)->Result<(),Error>{
        if change.op==Operation::Remove{return Err(Error::Denied);}
        self.consume_remote_review(scope,change,review,manager,policy,now,deadline)
    }
    fn consume_remote_review(&self,scope:&Scope,change:&Change,review:Review,
        manager:&ConnectorManager,policy:&Policy,now:u64,deadline:u64)->Result<(),Error>{
        self.check_remote_change(scope,change,manager,now,deadline)?;
        if now>=review.expires||deadline>review.expires||policy.decide(change.request())!=Decision::Ask
            ||!policy.authorize(change.request(),Some(review.approval),now)
                .map_err(|_|Error::Denied)?.matches(change.request(),now){
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn authorize_remote_commit(&self,scope:&Scope,change:Change,review:Review,
        manager:&ConnectorManager,policy:&Policy,now:u64,deadline:u64)->Result<RemoteCommitPermit,Error>{
        self.consume_remote_review(scope,&change,review,manager,policy,now,deadline)?;
        Ok(RemoteCommitPermit{change,expires:deadline})
    }
    /// No new approval minted after commit. Recheck the same linear permit,
    /// receipt and catalog; failure requires authoritative reconciliation.
    pub fn project_remote_commit(&mut self,scope:&Scope,permit:RemoteCommitPermit,
        manager:&mut ConnectorManager,receipt:crate::installation_journal::Receipt,now:u64)->Result<u64,Error>{
        if !receipt.validates(scope,&permit.change){return Err(Error::Denied);}
        self.check_remote_change(scope,&permit.change,manager,now,permit.expires)?;
        let id=permit.change.previous().or(permit.change.next()).ok_or(Error::Invalid)?.key.id.clone();
        let next=self.next()?;
        self.project_change(permit.change,manager,id,next,now)
    }

    /// Product candidate for own signed local packages. Persistence is
    /// authoritative: verify exact journal receipt and current signed bytes
    /// before projecting the metadata. Failure requires host reconciliation,
    /// never replay or roll back the committed journal automatically.
    #[cfg(feature = "signed-package-lab")]
    pub fn apply_signed(
        &mut self,
        scope: &Scope,
        change: Change,
        review: Review,
        manager: &mut ConnectorManager,
        policy: &Policy,
        now: u64,
        host_authorized: bool,
        journal: crate::installation_journal::Receipt,
        artifact: &crate::signed_package::InstalledArtifact,
        trust: &crate::signed_package::TrustBook,
        cancelled: impl FnMut() -> bool,
    ) -> Result<u64, Error> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        let entry = change.entry().ok_or(Error::Invalid)?;
        if entry.channel != Channel::LocalStdio
            || !journal.validates_signed(
                scope,
                &change,
                artifact.evidence(),
                artifact.manifest().permissions,
            )
        {
            return Err(Error::Denied);
        }
        artifact
            .verify(trust, scope, entry, now, cancelled)
            .map_err(|_| Error::Denied)?;
        self.apply(scope, change, review, manager, policy, now, host_authorized)
    }
    /// Project a committed remote install/update/rollback or retirement.
    /// A receipt is obtained only after the authoritative host journal commits.
    /// Failure fences account observations; caller must reconcile from durable state.
    pub fn apply_committed_remote(
        &mut self,
        scope: &Scope,
        change: Change,
        review: Review,
        manager: &mut ConnectorManager,
        policy: &Policy,
        now: u64,
        host_authorized: bool,
        receipt: crate::installation_journal::Receipt,
    ) -> Result<u64, Error> {
        if !host_authorized || manager.scope() != scope || !receipt.validates(scope, &change) {
            return Err(Error::Denied);
        }
        if change
            .entry()
            .is_some_and(|e| e.channel != Channel::RemoteHttp)
        {
            return Err(Error::Denied);
        }
        let id = change
            .previous()
            .or(change.next())
            .ok_or(Error::Invalid)?
            .key
            .id
            .clone();
        if change.operation() == Operation::Remove
            && !manager
                .installed()
                .any(|m| m.connector == id && m.transport == Transport::RemoteHttp)
        {
            return Err(Error::Denied);
        }
        // The journal committed before this projection. Revoke local handles
        // even if the remaining catalog review expires or state diverges.
        manager
            .invalidate_connectors(&BTreeSet::from([id]))
            .map_err(|_| Error::Manager)?;
        self.apply(scope, change, review, manager, policy, now, host_authorized)
    }
    /// Apply reviewed metadata to the existing connector manager. Existing
    /// accounts/exposure for that connector are revoked by install/uninstall.
    /// Host must hold both managers exclusively and persist authoritative
    /// install metadata separately. No automatic account reconnection.
    pub fn apply(
        &mut self,
        scope: &Scope,
        change: Change,
        review: Review,
        manager: &mut ConnectorManager,
        policy: &Policy,
        now: u64,
        host_authorized: bool,
    ) -> Result<u64, Error> {
        self.check(scope, change.revision, now)?;
        if manager.scope() != scope
            || !host_authorized
            || change.scope != *scope
            || change.epoch != self.epoch
            || policy.decide(&change.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        if now >= review.expires || (change.op != Operation::Remove && now >= self.expires) {
            return Err(Error::Expired);
        }
        let id = change
            .previous
            .as_ref()
            .or(change.next.as_ref())
            .ok_or(Error::Invalid)?
            .key
            .id
            .clone();
        if self.installed.get(&id) != change.previous.as_ref() {
            return Err(Error::Stale);
        }
        // Detect divergence between this catalog and the connector manager.
        let live = manager.installed().find(|m| m.connector == id);
        if match (&change.previous, live) {
            (None, None) => false,
            (Some(p), Some(m)) => p.key.version != m.version || p.manifest != m.manifest_sha256,
            _ => true,
        } {
            return Err(Error::Stale);
        }
        let next = self.next()?;
        let auth = policy
            .authorize(&change.request, Some(review.approval), now)
            .map_err(|_| Error::Denied)?;
        if !auth.matches(&change.request, now) {
            return Err(Error::Denied);
        }
        self.project_change(change,manager,id,next,now)
    }
    fn project_change(&mut self,change:Change,manager:&mut ConnectorManager,id:String,next:u64,now:u64)->Result<u64,Error>{
        match (&change.next, &change.entry) {
            (Some(n), Some(e)) => {
                let (_, d, t) = self.entries.get(&n.key).ok_or(Error::Stale)?;
                if *d != n.digest
                    || *t == Trust::Unverified
                    || (e.channel == Channel::LocalStdio && *t != Trust::SignatureVerified)
                    || entry_digest(e)? != *d
                {
                    return Err(Error::Stale);
                }
                manager
                    .install_reviewed(Manifest {
                        connector: id.clone(),
                        version: n.key.version.clone(),
                        manifest_sha256: n.manifest,
                        transport: match e.channel {
                            Channel::RemoteHttp => Transport::RemoteHttp,
                            Channel::LocalStdio => Transport::LocalStdio,
                        },
                    })
                    .map_err(|_| Error::Manager)?;
                if let Some(p) = change.previous {
                    let h = self.history.entry(id.clone()).or_default();
                    if !h.contains(&p) {
                        if h.len() == 16 {
                            h.remove(0);
                        }
                        h.push(p);
                    }
                }
                self.installed.insert(id, n.clone());
            }
            (None, None) => {
                manager.uninstall(&id).map_err(|_| Error::Manager)?;
                self.installed.remove(&id);
                self.history.remove(&id);
            }
            _ => return Err(Error::Invalid),
        }
        self.revision = next;
        self.observed = now;
        Ok(next)
    }
}
