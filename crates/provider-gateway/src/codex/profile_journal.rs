//! Local Codex profile ownership journal, NOT the central account registry,
//! a vault or a credential broker. No tokens, filesystem paths, email, OAuth
//! URLs, or provider payloads are persisted. The principal must validate ACLs,
//! canonical aliases and storage durability, and serialize all native effects.
//! A crash retains every reservation. Never clear a hold from timeout alone.
use crate::{AccountKey, AccountSnapshot, AccountState, Billing, Scope};
use crate::lifecycle::{Digest, process::onboarding::{Prepared, Registration}};
use ai_domain::{EvidenceId, RunId};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write}, path::Path};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORDS: u64 = 16384;
const MAX_PROFILES: usize = 256;
const MAX_LINE: usize = 16 * 1024;
const MAX_TTL_MS: u64 = 60_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Io, Busy, Path, Integrity, Limit, Stale, State, Review, Uncertain }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status { Enrolling, Ready, InUse, Revoked, Uncertain, LoggingOut, LoggedOut }
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key { owner: String, provider: String, account: String }
impl From<&AccountKey> for Key {
    fn from(a: &AccountKey) -> Self {
        Self { owner: a.owner.as_str().into(), provider: a.provider.as_str().into(), account: a.account.as_str().into() }
    }
}
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn nonzero(d: Digest) -> bool { d != [0;32] }
impl Key {
    fn valid(&self) -> bool { [&self.owner, &self.provider, &self.account].into_iter().all(|s| valid_id(s)) }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    profile: Digest, release: Digest, schema: Digest, policy: Digest,
    identity: Option<Digest>, generation: u64, status: Status,
    hold: Option<String>, fingerprint: Digest,
}
/// Metadata view: never a credential or permission to launch. A ready row
/// must still be matched to fresh account, registry and broker observations.
#[derive(Clone, PartialEq, Eq)]
pub struct View {
    pub profile: Digest, pub release: Digest, pub schema: Digest,
    pub policy: Digest, pub identity: Option<Digest>,
    pub generation: u64, pub status: Status, pub held: bool,
}
impl From<&Profile> for View {
    fn from(p: &Profile) -> Self {
        Self { profile: p.profile, release: p.release, schema: p.schema, policy: p.policy,
            identity: p.identity, generation: p.generation, status: p.status, held: p.hold.is_some() }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Enroll { key: Key, profile: Digest, release: Digest, schema: Digest, policy: Digest,
        fingerprint: Digest, expected_identity: Option<Digest> },
    Register { key: Key, generation: u64, claim: String, fingerprint: Digest,
        identity: Digest, identity_evidence: String, exit_evidence: String },
    Acquire { key: Key, generation: u64, run: String },
    Release { key: Key, generation: u64, run: String },
    Revoke { key: Key, generation: u64 },
    Fence { key: Key, generation: u64 },
    Reconcile { key: Key, generation: u64, logged_out: bool },
    BeginLogout { key: Key, generation: u64 },
    FinishLogout { key: Key, generation: u64, claim: String },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry { sequence: u64, previous: Digest, at_ms: u64, evidence: String, change: Change }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header { version: u8, journal: Digest }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record { entry: Entry, checksum: Digest }
#[derive(Clone, Default)]
struct State {
    profiles: BTreeMap<Key, Profile>,
    evidence: BTreeSet<String>,
    runs: BTreeSet<String>,
    sequence: u64,
    now: u64,
}
impl State {
    fn apply(&mut self, e: &Entry) -> Result<(), Error> {
        if e.sequence != self.sequence.checked_add(1).ok_or(Error::Limit)? || e.sequence > MAX_RECORDS
            || e.at_ms < self.now || !valid_id(&e.evidence) || self.evidence.contains(&e.evidence) {
            return Err(Error::Integrity);
        }
        let key = match &e.change {
            Change::Enroll { key, .. } | Change::Register { key, .. } | Change::Acquire { key, .. }
            | Change::Release { key, .. } | Change::Revoke { key, .. } | Change::Fence { key, .. }
            | Change::Reconcile { key, .. } | Change::BeginLogout { key, .. }
            | Change::FinishLogout { key, .. } => key,
        };
        if !key.valid() { return Err(Error::Integrity); }
        match &e.change {
            Change::Enroll { profile, release, schema, policy, fingerprint, expected_identity, .. } => {
                if ![*profile,*release,*schema,*policy,*fingerprint].into_iter().all(nonzero)
                    || expected_identity.is_some_and(|d| !nonzero(d)) { return Err(Error::Review); }
                // A tombstone retains the old identity/profile forever in this
                // journal. No silent replacement or reuse of another slot.
                if self.profiles.contains_key(key) || self.profiles.values().any(|p| p.profile == *profile) {
                    return Err(Error::Busy);
                }
                if self.profiles.len() >= MAX_PROFILES { return Err(Error::Limit); }
                self.profiles.insert(key.clone(), Profile { profile: *profile, release: *release,
                    schema: *schema, policy: *policy, identity: *expected_identity, generation: 1,
                    status: Status::Enrolling, hold: Some(e.evidence.clone()), fingerprint: *fingerprint });
            },
            Change::Register { generation, claim, fingerprint, identity, identity_evidence, exit_evidence, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.status != Status::Enrolling || p.hold.as_ref() != Some(claim)
                    || p.fingerprint != *fingerprint || !nonzero(*identity)
                    || p.identity.is_some_and(|d| d != *identity)
                    || !valid_id(identity_evidence) || !valid_id(exit_evidence)
                    || identity_evidence == exit_evidence || identity_evidence == &e.evidence
                    || exit_evidence == &e.evidence || self.evidence.contains(identity_evidence)
                    || self.evidence.contains(exit_evidence) {
                    return Err(Error::Review);
                }
                p.identity = Some(*identity); p.status = Status::Ready; p.hold = None;
                self.evidence.insert(identity_evidence.clone()); self.evidence.insert(exit_evidence.clone());
            },
            Change::Acquire { generation, run, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.status != Status::Ready || p.hold.is_some()
                    || p.identity.is_none() || !valid_id(run) || self.runs.contains(run) {
                    return Err(Error::State);
                }
                p.status = Status::InUse; p.hold = Some(run.clone()); self.runs.insert(run.clone());
            },
            Change::Release { generation, run, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.status != Status::InUse || p.hold.as_ref() != Some(run) {
                    return Err(Error::Stale);
                }
                p.status = Status::Ready; p.hold = None;
            },
            Change::Revoke { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || matches!(p.status, Status::Revoked | Status::LoggingOut | Status::LoggedOut) {
                    return Err(Error::Stale);
                }
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::Revoked; // keep outstanding hold
            },
            Change::Fence { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.hold.is_none()
                    || !matches!(p.status, Status::Enrolling | Status::InUse) {
                    return Err(Error::State);
                }
                p.status = Status::Uncertain;
            },
            Change::BeginLogout { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.status != Status::Revoked
                    || p.hold.is_some() || p.identity.is_none() {
                    return Err(Error::State);
                }
                p.status = Status::LoggingOut;
                p.hold = Some(e.evidence.clone());
            },
            Change::FinishLogout { generation, claim, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || p.status != Status::LoggingOut
                    || p.hold.as_ref() != Some(claim) {
                    return Err(Error::Stale);
                }
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::LoggedOut;
                p.hold = None;
            },
            Change::Reconcile { generation, logged_out, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation || !matches!(p.status, Status::Revoked | Status::Uncertain | Status::LoggingOut) {
                    return Err(Error::State);
                }
                // Reconciliation cannot re-enable a revoked or uncertain
                // generation. A fresh enrollment is a separate reviewed slot.
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = if *logged_out { Status::LoggedOut } else { Status::Revoked };
                p.hold = None;
            },
        }
        self.evidence.insert(e.evidence.clone());
        self.sequence = e.sequence; self.now = e.at_ms;
        Ok(())
    }
}
fn hash(bytes: &[u8]) -> Digest { Sha256::digest(bytes).into() }
fn encoded<T: Serialize>(v: &T) -> Result<Vec<u8>, Error> {
    let b = serde_json::to_vec(v).map_err(|_| Error::Integrity)?;
    if b.len() > MAX_LINE { return Err(Error::Limit); } Ok(b)
}
fn verify_path(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() || fs::symlink_metadata(path).map_err(|_| Error::Path)?.file_type().is_symlink()
        || !fs::metadata(path).map_err(|_| Error::Path)?.is_file() { return Err(Error::Path); }
    Ok(())
}
/// One exclusive file lease for the principal. The caller must guarantee
/// the path is the reviewed local journal (including parents and aliases).
/// It is append-only, bounded and checksum chained, not tamper-proof.
/// No automatic truncation/repair or lock breaking after crash.
pub struct Journal {
    file: File,
    state: State,
    tail: Digest,
    length: u64,
    poisoned: bool,
}
impl Journal {
    /// Explicit initialization only, never overwrite. The host must persist
    /// the expected journal ID and ensure directory durability before use.
    pub fn create(path: &Path, journal: Digest) -> Result<Self, Error> {
        if !path.is_absolute() || !nonzero(journal) { return Err(Error::Path); }
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
        let mut file = opts.open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        let header = encoded(&Header { version: 1, journal })?;
        let tail = hash(&header);
        file.write_all(&header).and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all()).map_err(|_| Error::Uncertain)?;
        Ok(Self { file, state: State::default(), tail, length: header.len() as u64 + 1, poisoned: false })
    }
    pub fn open(path: &Path, expected_journal: Digest) -> Result<Self, Error> {
        verify_path(path)?;
        if !nonzero(expected_journal) { return Err(Error::Review); }
        let mut file = OpenOptions::new().read(true).write(true).open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        let mut bytes = Vec::new();
        (&mut file).take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| Error::Io)?;
        if bytes.len() as u64 > MAX_BYTES || bytes.last() != Some(&b'\n') { return Err(Error::Integrity); }
        let mut lines = bytes[..bytes.len()-1].split(|b| *b == b'\n');
        let raw = lines.next().ok_or(Error::Integrity)?;
        if raw.len() > MAX_LINE { return Err(Error::Limit); }
        let header: Header = serde_json::from_slice(raw).map_err(|_| Error::Integrity)?;
        if header.version != 1 || header.journal != expected_journal || encoded(&header)? != raw {
            return Err(Error::Integrity);
        }
        let mut tail = hash(raw);
        let mut state = State::default();
        for line in lines {
            if line.len() > MAX_LINE { return Err(Error::Limit); }
            let r: Record = serde_json::from_slice(line).map_err(|_| Error::Integrity)?;
            if r.entry.previous != tail || r.checksum != hash(&encoded(&r.entry)?) || encoded(&r)? != line {
                return Err(Error::Integrity);
            }
            state.apply(&r.entry).map_err(|_| Error::Integrity)?;
            tail = r.checksum;
        }
        file.seek(SeekFrom::End(0)).map_err(|_| Error::Io)?;
        Ok(Self { file, state, tail, length: bytes.len() as u64, poisoned: false })
    }
    fn healthy(&self) -> Result<(), Error> { if self.poisoned { Err(Error::Uncertain) } else { Ok(()) } }
    fn append(&mut self, now: u64, evidence: &EvidenceId, change: Change) -> Result<(), Error> {
        self.healthy()?;
        let entry = Entry { sequence: self.state.sequence.checked_add(1).ok_or(Error::Limit)?,
            previous: self.tail, at_ms: now, evidence: evidence.as_str().into(), change };
        let mut candidate = self.state.clone(); candidate.apply(&entry)?;
        let checksum = hash(&encoded(&entry)?);
        let bytes = encoded(&Record { entry, checksum })?;
        let length = self.length.checked_add(bytes.len() as u64 + 1).ok_or(Error::Limit)?;
        if length > MAX_BYTES { return Err(Error::Limit); }
        // Never allow a caller to repeat an ambiguous partial append.
        self.poisoned = true;
        if self.file.metadata().map_err(|_| Error::Uncertain)?.len() != self.length {
            return Err(Error::Uncertain);
        }
        self.file.write_all(&bytes).and_then(|_| self.file.write_all(b"\n"))
            .and_then(|_| self.file.sync_all()).map_err(|_| Error::Uncertain)?;
        self.state = candidate; self.tail = checksum; self.length = length;
        self.poisoned = false; Ok(())
    }
    pub fn view(&self, account: &AccountKey) -> Result<Option<View>, Error> {
        self.healthy()?; Ok(self.state.profiles.get(&Key::from(account)).map(View::from))
    }
    /// Called by the onboarding host BEFORE spawning the child. Profile
    /// identity/path ownership must already have been independently reviewed.
    pub fn reserve_onboarding(&mut self, p: &Prepared, claim: &EvidenceId, now: u64) -> Result<(), Error> {
        let r = p.review();
        if now < r.observed_ms || now >= r.expires_ms || !r.confirmed || !r.principal_local
            || !r.fresh_exclusive_profile || !r.no_active_runs || !r.official_config_verified || claim == &r.evidence {
            return Err(Error::Review);
        }
        self.append(now, claim, Change::Enroll { key: Key::from(&r.account), profile: r.profile_root,
            release: r.release, schema: r.schema, policy: r.policy_revision, fingerprint: p.fingerprint(),
            expected_identity: r.expected_identity })
    }
    pub fn check_onboarding(&self, p: &Prepared, claim: &EvidenceId, now: u64) -> Result<(), Error> {
        self.healthy()?;
        let r = p.review();
        let slot = self.state.profiles.get(&Key::from(&r.account)).ok_or(Error::State)?;
        if now < self.state.now || now >= r.expires_ms || slot.status != Status::Enrolling
            || slot.fingerprint != p.fingerprint() || slot.hold.as_deref() != Some(claim.as_str()) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Requires the actual non-clone receipt from LoginProcess::finish and
    /// independent central registry commit evidence. This local row alone
    /// cannot authorize any provider use. Cross-store atomicity belongs to
    /// the host; ambiguity must leave the profile fenced.
    pub fn register(&mut self, r: Registration, registry_commit: &EvidenceId, now: u64) -> Result<(), Error> {
        let key = Key::from(r.receipt.account());
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if r.receipt.profile_root() != p.profile || r.receipt.release() != p.release
            || r.receipt.schema() != p.schema || r.receipt.policy_revision() != p.policy
            || r.receipt.verified_ms() > now || now.saturating_sub(r.receipt.verified_ms()) >= MAX_TTL_MS {
            return Err(Error::Review);
        }
        self.append(now, registry_commit, Change::Register { key, generation: p.generation,
            claim: r.claim.as_str().into(), fingerprint: r.fingerprint, identity: r.receipt.identity(),
            identity_evidence: r.receipt.evidence().as_str().into(), exit_evidence: r.exit_evidence.as_str().into() })
    }

    /// Explicit account selection only. No ranking by usage, fallback or
    /// quota-based rotation. The central account registry and broker must
    /// separately verify the current generation, workspace and permissions.
    pub fn acquire(&mut self, now: u64, review: &SelectionReview) -> Result<(), Error> {
        let key = Key::from(&review.snapshot.key);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if review.snapshot.scope != review.scope || review.scope.owner != review.snapshot.key.owner
            || review.snapshot.billing != Billing::Subscription || review.snapshot.state != AccountState::Active
            || now >= review.snapshot.valid_until_ms || review.observed_ms > now || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || p.profile != review.profile || p.identity != Some(review.identity)
            || p.release != review.release || p.policy != review.policy || p.generation != review.generation
            || !review.confirmed || !review.registry_verified || !review.official_route_verified
            || !review.zero_additional_api_cost {
            return Err(Error::Review);
        }
        self.append(now, &review.evidence, Change::Acquire { key, generation: review.generation,
            run: review.run.as_str().into() })
    }
    pub fn check_run(&self, account: &AccountKey, generation: u64, run: &RunId) -> Result<(), Error> {
        self.healthy()?;
        let p = self.state.profiles.get(&Key::from(account)).ok_or(Error::State)?;
        if p.status != Status::InUse || p.generation != generation || p.hold.as_deref() != Some(run.as_str()) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Host implementation helper for pinned polling. A current journal
    /// hold is necessary but does not replace the central broker/registry,
    /// authenticated schema, OS isolation or entitlement review.
    pub fn check_active_auth(&self, generation: u64,
        review: &crate::codex::wire_v2::auth_events::ActiveReview<'_>) -> Result<(), Error> {
        let account = &review.thread.binding().selection().account;
        self.check_run(account, generation, &review.lease.run)?;
        let p = self.state.profiles.get(&Key::from(account)).ok_or(Error::State)?;
        if account.provider.as_str() != "codex" || review.now_ms < self.state.now
            || review.now_ms >= review.lease.deadline_ms
            || p.profile != review.profile || p.identity != Some(review.identity)
            || p.release != review.release || p.policy != review.policy {
            return Err(Error::Review);
        }
        Ok(())
    }
    /// Fail-closed durable fence for the exact run; stale run observations
    /// cannot fence a newer hold at the same credential generation.
    pub fn fence_run(&mut self, now: u64, account: &AccountKey, generation: u64,
        run: &RunId, evidence: &EvidenceId) -> Result<(), Error> {
        self.check_run(account, generation, run)?;
        self.fence(now, account, generation, evidence)
    }
    pub fn release(&mut self, now: u64, review: &ReleaseReview) -> Result<(), Error> {
        if !review.exit_verified || !review.effects_resolved || !review.checkpoint_verified { return Err(Error::Review); }
        self.append(now, &review.evidence, Change::Release { key: Key::from(&review.account),
            generation: review.generation, run: review.run.as_str().into() })
    }
    /// Latch revocation before stopping the worker. Generation changes
    /// immediately and outstanding holds survive until reconciliation.
    pub fn revoke(&mut self, now: u64, account: &AccountKey, generation: u64,
        confirmed: bool, evidence: &EvidenceId) -> Result<(), Error> {
        if !confirmed { return Err(Error::Review); }
        self.append(now, evidence, Change::Revoke { key: Key::from(account), generation })
    }
    pub fn fence(&mut self, now: u64, account: &AccountKey, generation: u64, evidence: &EvidenceId) -> Result<(), Error> {
        self.append(now, evidence, Change::Fence { key: Key::from(account), generation })
    }
    /// Durable, exclusive physical logout claim. Revocation and cleanup
    /// of prior workers must already have been committed; never run logout
    /// concurrently with inference or onboarding.
    pub(crate) fn begin_logout(&mut self, now: u64,
        review: &crate::codex::wire_v2::logout::Review) -> Result<(), Error> {
        self.healthy()?;
        let key = Key::from(&review.account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if !review.valid_at(now) || p.profile != review.profile || p.identity != Some(review.identity)
            || p.release != review.release || p.schema != review.schema || p.policy != review.policy {
            return Err(Error::Review);
        }
        self.append(now, &review.evidence, Change::BeginLogout { key, generation: review.generation })
    }
    pub(crate) fn check_logout(&self, now: u64,
        review: &crate::codex::wire_v2::logout::Review) -> Result<(), Error> {
        self.healthy()?;
        let p = self.state.profiles.get(&Key::from(&review.account)).ok_or(Error::State)?;
        if now < self.state.now || !review.valid_at(now) || p.generation != review.generation
            || p.status != Status::LoggingOut || p.hold.as_deref() != Some(review.evidence.as_str())
            || p.profile != review.profile || p.identity != Some(review.identity)
            || p.release != review.release || p.schema != review.schema || p.policy != review.policy {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Only the dedicated physical supervisor calls this after verified
    /// native readback, direct reaping and independent exit/credential evidence.
    pub(crate) fn finish_logout(&mut self, now: u64,
        review: &crate::codex::wire_v2::logout::Review, evidence: &EvidenceId) -> Result<(), Error> {
        self.check_logout(now, review)?;
        self.append(now, evidence, Change::FinishLogout { key: Key::from(&review.account),
            generation: review.generation, claim: review.evidence.as_str().into() })
    }

    /// Cleanup evidence is not a native logout implementation. The host
    /// must verify actual logout and all resources before setting logged_out.
    pub fn reconcile(&mut self, now: u64, review: &ReconcileReview) -> Result<(), Error> {
        if !review.confirmed || !review.exit_verified || !review.effects_resolved
            || !review.registry_revocation_verified { return Err(Error::Review); }
        self.append(now, &review.evidence, Change::Reconcile { key: Key::from(&review.account),
            generation: review.generation, logged_out: review.logout_verified })
    }
}
/// Trusted host review, not IPC input or a provider assertion.
pub struct SelectionReview {
    pub snapshot: AccountSnapshot, pub scope: Scope, pub generation: u64,
    pub profile: Digest, pub identity: Digest, pub release: Digest, pub policy: Digest,
    pub run: RunId, pub observed_ms: u64, pub expires_ms: u64, pub evidence: EvidenceId,
    pub confirmed: bool, pub registry_verified: bool, pub official_route_verified: bool,
    pub zero_additional_api_cost: bool,
}
pub struct ReleaseReview {
    pub account: AccountKey, pub generation: u64, pub run: RunId, pub evidence: EvidenceId,
    pub exit_verified: bool, pub effects_resolved: bool, pub checkpoint_verified: bool,
}
pub struct ReconcileReview {
    pub account: AccountKey, pub generation: u64, pub evidence: EvidenceId,
    pub confirmed: bool, pub exit_verified: bool, pub effects_resolved: bool,
    pub registry_revocation_verified: bool, pub logout_verified: bool,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, ProviderId};
    use ai_domain::OwnerId;
    fn ev(s: &str) -> EvidenceId { EvidenceId::parse(s).unwrap() }
    fn key(s: &str) -> AccountKey {
        AccountKey { owner: OwnerId::parse("owner").unwrap(), provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse(s).unwrap() }
    }
    fn enroll(k: &AccountKey, profile: Digest) -> Change {
        Change::Enroll { key: Key::from(k), profile, release: [2;32], schema: [3;32],
            policy: [4;32], fingerprint: [5;32], expected_identity: Some([6;32]) }
    }
    fn registered(j: &mut Journal, k: &AccountKey) {
        j.append(1, &ev("claim"), enroll(k, [1;32])).unwrap();
        j.append(2, &ev("registry"), Change::Register { key: Key::from(k), generation: 1,
            claim: "claim".into(), fingerprint: [5;32], identity: [6;32],
            identity_evidence: "identity".into(), exit_evidence: "exit".into() }).unwrap();
    }
    #[test]
    fn run_fence_does_not_target_a_different_hold_and_survives_reopen() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap();
        registered(&mut j, &k);
        let run = RunId::parse("run").unwrap();
        j.append(3, &ev("acquire"), Change::Acquire { key: Key::from(&k), generation: 1, run: "run".into() }).unwrap();
        assert!(j.fence_run(4, &k, 1, &RunId::parse("stale").unwrap(), &ev("wrong")).is_err());
        assert!(j.check_run(&k, 1, &run).is_ok());
        j.fence_run(4, &k, 1, &run, &ev("fence")).unwrap();
        drop(j);
        let j = Journal::open(&path, [9;32]).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Uncertain);
        assert!(j.view(&k).unwrap().unwrap().held);
        assert!(j.check_run(&k, 1, &run).is_err());
    }
    #[test]
    fn logout_claim_survives_restart_and_requires_exact_generation() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap();
        registered(&mut j, &k);
        let mut r = crate::codex::wire_v2::logout::Review {
            account:k.clone(), generation:2, profile:[1;32], release:[2;32], schema:[3;32],
            policy:[4;32], identity:[6;32], observed_ms:2, expires_ms:30,
            evidence:ev("logout"), confirmed:true,
        };
        assert!(j.begin_logout(3, &r).is_err());
        j.revoke(3, &k, 1, true, &ev("revoke")).unwrap();
        j.begin_logout(4, &r).unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9;32]).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::LoggingOut);
        assert!(j.view(&k).unwrap().unwrap().held);
        assert!(j.begin_logout(5, &r).is_err());
        r.generation = 1;
        assert!(j.finish_logout(5, &r, &ev("exit2")).is_err());
        r.generation = 2;
        assert!(j.finish_logout(30, &r, &ev("exit2")).is_err());
        j.finish_logout(6, &r, &ev("exit2")).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::LoggedOut);
        assert!(!j.view(&k).unwrap().unwrap().held);
        assert!(j.finish_logout(7, &r, &ev("exit3")).is_err());
    }
    #[test]
    fn reservations_survive_reopen_and_block_duplicate_profile() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("profiles.log");
        let a = key("a"); let b = key("b");
        let mut j = Journal::create(&path, [9;32]).unwrap();
        j.append(1, &ev("claim"), enroll(&a, [1;32])).unwrap();
        assert!(Journal::open(&path, [9;32]).is_err()); drop(j);
        let mut j = Journal::open(&path, [9;32]).unwrap();
        let v = j.view(&a).unwrap().unwrap(); assert_eq!(v.status, Status::Enrolling); assert!(v.held);
        assert!(j.append(2, &ev("claim2"), enroll(&b, [1;32])).is_err());
    }
    #[test]
    fn revoked_generation_fences_run_and_survives_restart() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("profiles.log"); let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap(); registered(&mut j, &k);
        let run = RunId::parse("run").unwrap();
        j.append(3, &ev("acquire"), Change::Acquire { key: Key::from(&k), generation: 1, run: "run".into() }).unwrap();
        assert!(j.check_run(&k, 1, &run).is_ok());
        j.revoke(4, &k, 1, true, &ev("revoke")).unwrap(); drop(j);
        let mut j = Journal::open(&path, [9;32]).unwrap();
        assert!(j.check_run(&k, 1, &run).is_err());
        let v = j.view(&k).unwrap().unwrap(); assert_eq!(v.generation, 2); assert!(v.held);
        assert!(j.release(5, &ReleaseReview { account:k.clone(),generation:1,run,evidence:ev("release"),
            exit_verified:true,effects_resolved:true,checkpoint_verified:true }).is_err());
        j.reconcile(5, &ReconcileReview { account:k.clone(),generation:2,evidence:ev("reconcile"),
            confirmed:true,exit_verified:true,effects_resolved:true,registry_revocation_verified:true,logout_verified:true }).unwrap();
        let v = j.view(&k).unwrap().unwrap(); assert_eq!(v.status, Status::LoggedOut); assert!(!v.held);
    }
    #[test]
    fn corrupted_or_partial_journal_is_never_repaired_automatically() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("profiles.log"); let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap(); registered(&mut j, &k); drop(j);
        assert!(Journal::open(&path, [8;32]).is_err());
        let clean = fs::read(&path).unwrap();
        let mut damaged = clean.clone(); damaged.pop(); fs::write(&path, damaged).unwrap();
        assert!(Journal::open(&path, [9;32]).is_err());
        let altered = String::from_utf8(clean).unwrap().replace("\"generation\":1", "\"generation\":2");
        fs::write(&path, altered).unwrap();
        assert!(Journal::open(&path, [9;32]).is_err());
    }
    #[test]
    fn no_replay_of_released_run_or_evidence() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("profiles.log"); let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap(); registered(&mut j, &k);
        let c = Change::Acquire { key: Key::from(&k), generation: 1, run: "run".into() };
        j.append(3, &ev("acquire"), c.clone()).unwrap();
        j.release(4, &ReleaseReview { account:k.clone(),generation:1,run:RunId::parse("run").unwrap(),
            evidence:ev("release"),exit_verified:true,effects_resolved:true,checkpoint_verified:true }).unwrap();
        assert!(j.append(5, &ev("new"), c).is_err());
        assert!(j.revoke(5, &k, 1, true, &ev("release")).is_err());
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Ready);
    }
    #[test]
    fn ambiguous_onboarding_never_becomes_ready_by_reconciliation() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("profiles.log"); let k = key("a");
        let mut j = Journal::create(&path, [9;32]).unwrap();
        j.append(1, &ev("claim"), enroll(&k, [1;32])).unwrap();
        j.fence(2, &k, 1, &ev("fence")).unwrap(); drop(j);
        let mut j = Journal::open(&path, [9;32]).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Uncertain);
        j.reconcile(3, &ReconcileReview { account:k.clone(),generation:1,evidence:ev("reconcile"),
            confirmed:true,exit_verified:true,effects_resolved:true,registry_revocation_verified:true,logout_verified:false }).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Revoked);
        assert!(j.append(4, &ev("new"), enroll(&k, [2;32])).is_err());
    }
}
