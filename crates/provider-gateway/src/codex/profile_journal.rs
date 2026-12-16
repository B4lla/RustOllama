//! Local Codex profile ownership journal, NOT the central account registry,
//! a vault or a credential broker. No tokens, filesystem paths, email, OAuth
//! URLs, or provider payloads are persisted. The principal must validate ACLs,
//! canonical aliases and storage durability, and serialize all native effects.
//! A crash retains every reservation. Never clear a hold from timeout alone.
use crate::codex::checkpoint::{Anchor, CheckpointView, Claim, RestoreReview, Saved, Stamp};
use crate::codex::{ConnectionId, wire_v2::auth_events::ActiveReview};
use crate::lifecycle::{
    Digest,
    process::onboarding::{Prepared, Registration},
};
use crate::lifecycle::{Lease, process::reuse::Retention};
use crate::lifecycle::{
    Pool,
    sessions::{Book, Handoff, Kind, Segment},
};
use crate::{
    AccountId, AccountKey, AccountSnapshot, AccountState, Billing, Negotiated, Scope, ThreadId,
};
use ai_domain::{EvidenceId, OwnerId, RunId};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORDS: u64 = 16384;
const MAX_PROFILES: usize = 256;
const MAX_LINE: usize = 16 * 1024;
const MAX_TTL_MS: u64 = 60_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Io,
    Busy,
    Path,
    Integrity,
    Limit,
    Stale,
    State,
    Review,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Enrolling,
    RegistrationPending,
    Ready,
    InUse,
    Parked,
    Revoked,
    Uncertain,
    LoggingOut,
    LoggedOut,
    Removed,
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    owner: String,
    provider: String,
    account: String,
}
impl From<&AccountKey> for Key {
    fn from(a: &AccountKey) -> Self {
        Self {
            owner: a.owner.as_str().into(),
            provider: a.provider.as_str().into(),
            account: a.account.as_str().into(),
        }
    }
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}
impl Key {
    fn valid(&self) -> bool {
        [&self.owner, &self.provider, &self.account]
            .into_iter()
            .all(|s| valid_id(s))
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    profile: Digest,
    release: Digest,
    schema: Digest,
    policy: Digest,
    identity: Option<Digest>,
    generation: u64,
    status: Status,
    hold: Option<String>,
    fingerprint: Digest,
}
/// Metadata view: never a credential or permission to launch. A ready row
/// must still be matched to fresh account, registry and broker observations.
#[derive(Clone, PartialEq, Eq)]
pub struct View {
    pub profile: Digest,
    pub release: Digest,
    pub schema: Digest,
    pub policy: Digest,
    pub identity: Option<Digest>,
    pub generation: u64,
    pub status: Status,
    pub held: bool,
}
impl From<&Profile> for View {
    fn from(p: &Profile) -> Self {
        Self {
            profile: p.profile,
            release: p.release,
            schema: p.schema,
            policy: p.policy,
            identity: p.identity,
            generation: p.generation,
            status: p.status,
            held: p.hold.is_some(),
        }
    }
}
/// Opaque identity of a retained child, not an OS handle or a grant.
/// The connection digest is derived from the host's internal connection ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParkIdentity {
    pub worker_epoch: Digest,
    pub worker_id: u64,
    pub connection: Digest,
}
impl ParkIdentity {
    pub fn from_connection(worker: crate::lifecycle::WorkerId, connection: &ConnectionId) -> Self {
        let mut h = Sha256::new();
        h.update(b"rust-ai/codex-retained-connection/v1");
        h.update(connection.as_str().as_bytes());
        Self {
            worker_epoch: worker.epoch,
            worker_id: worker.id,
            connection: h.finalize().into(),
        }
    }
    fn valid(self) -> bool {
        nonzero(self.worker_epoch) && self.worker_id != 0 && nonzero(self.connection)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Enroll {
        key: Key,
        profile: Digest,
        release: Digest,
        schema: Digest,
        policy: Digest,
        fingerprint: Digest,
        expected_identity: Option<Digest>,
    },
    Register {
        key: Key,
        generation: u64,
        claim: String,
        fingerprint: Digest,
        identity: Digest,
        identity_evidence: String,
        exit_evidence: String,
    },
    StageRegistration {
        key: Key,
        generation: u64,
        claim: String,
        fingerprint: Digest,
        identity: Digest,
        identity_evidence: String,
        exit_evidence: String,
    },
    ActivateRegistration {
        key: Key,
        generation: u64,
        claim: String,
        staged: String,
    },
    Remove {
        key: Key,
        generation: u64,
    },
    SwitchAccount {
        key: Key,
        target: Key,
        source_generation: u64,
        target_generation: u64,
        source: Stamp,
        destination: Stamp,
        selection_evidence: String,
    },
    Acquire {
        key: Key,
        generation: u64,
        run: String,
    },
    Release {
        key: Key,
        generation: u64,
        run: String,
    },
    AcquireScoped {
        key: Key,
        generation: u64,
        run: String,
        claim: Claim,
    },
    ReleaseCheckpoint {
        key: Key,
        generation: u64,
        run: String,
        saved: Saved,
    },
    ParkCheckpoint {
        key: Key,
        generation: u64,
        run: String,
        saved: Saved,
        child: ParkIdentity,
    },
    ReacquireParked {
        key: Key,
        generation: u64,
        previous_run: String,
        run: String,
        claim: Claim,
        child: ParkIdentity,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_evidence: Option<String>,
    },
    ReleaseParked {
        key: Key,
        generation: u64,
        run: String,
        child: ParkIdentity,
    },
    Revoke {
        key: Key,
        generation: u64,
    },
    Fence {
        key: Key,
        generation: u64,
    },
    Reconcile {
        key: Key,
        generation: u64,
        logged_out: bool,
    },
    RecoverScoped {
        key: Key,
        generation: u64,
        run: String,
        stamp: Stamp,
        physical: String,
        effects: String,
        registry: String,
        history_review: String,
        history: Digest,
        workspace: Digest,
    },
    BeginLogout {
        key: Key,
        generation: u64,
    },
    FinishLogout {
        key: Key,
        generation: u64,
        claim: String,
    },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    sequence: u64,
    previous: Digest,
    at_ms: u64,
    evidence: String,
    change: Change,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u8,
    journal: Digest,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    entry: Entry,
    checksum: Digest,
}
#[derive(Clone)]
struct SwitchRecord {
    source_key: Key,
    target_key: Key,
    source: Stamp,
    destination: Stamp,
    target_generation: u64,
    evidence: String,
}
#[derive(Clone, Default)]
struct State {
    profiles: BTreeMap<Key, Profile>,
    registration_pending: BTreeMap<Key, String>,
    registration_receipts: BTreeMap<Key, String>,
    switches: BTreeMap<String, SwitchRecord>,
    evidence: BTreeSet<String>,
    runs: BTreeSet<String>,
    scoped: BTreeMap<Key, Claim>,
    checkpoints: BTreeMap<(Key, String), Saved>,
    parked: BTreeMap<Key, ParkIdentity>,
    retained_active: BTreeMap<Key, ParkIdentity>,
    sequence: u64,
    now: u64,
}
impl State {
    fn apply(&mut self, e: &Entry) -> Result<(), Error> {
        if e.sequence != self.sequence.checked_add(1).ok_or(Error::Limit)?
            || e.sequence > MAX_RECORDS
            || e.at_ms < self.now
            || !valid_id(&e.evidence)
            || self.evidence.contains(&e.evidence)
        {
            return Err(Error::Integrity);
        }
        let key = match &e.change {
            Change::Enroll { key, .. }
            | Change::Register { key, .. }
            | Change::StageRegistration { key, .. }
            | Change::ActivateRegistration { key, .. }
            | Change::Remove { key, .. }
            | Change::SwitchAccount { key, .. }
            | Change::Acquire { key, .. }
            | Change::Release { key, .. }
            | Change::Revoke { key, .. }
            | Change::Fence { key, .. }
            | Change::Reconcile { key, .. }
            | Change::RecoverScoped { key, .. }
            | Change::BeginLogout { key, .. }
            | Change::FinishLogout { key, .. }
            | Change::AcquireScoped { key, .. }
            | Change::ReleaseCheckpoint { key, .. }
            | Change::ParkCheckpoint { key, .. }
            | Change::ReacquireParked { key, .. }
            | Change::ReleaseParked { key, .. } => key,
        };
        if !key.valid() {
            return Err(Error::Integrity);
        }
        match &e.change {
            Change::Enroll {
                profile,
                release,
                schema,
                policy,
                fingerprint,
                expected_identity,
                ..
            } => {
                if ![*profile, *release, *schema, *policy, *fingerprint]
                    .into_iter()
                    .all(nonzero)
                    || expected_identity.is_some_and(|d| !nonzero(d))
                {
                    return Err(Error::Review);
                }
                // A tombstone retains the old identity/profile forever in this
                // journal. No silent replacement or reuse of another slot.
                if self.profiles.contains_key(key)
                    || self.profiles.values().any(|p| p.profile == *profile)
                {
                    return Err(Error::Busy);
                }
                if self.profiles.len() >= MAX_PROFILES {
                    return Err(Error::Limit);
                }
                self.profiles.insert(
                    key.clone(),
                    Profile {
                        profile: *profile,
                        release: *release,
                        schema: *schema,
                        policy: *policy,
                        identity: *expected_identity,
                        generation: 1,
                        status: Status::Enrolling,
                        hold: Some(e.evidence.clone()),
                        fingerprint: *fingerprint,
                    },
                );
            }
            Change::Register {
                generation,
                claim,
                fingerprint,
                identity,
                identity_evidence,
                exit_evidence,
                ..
            }
            | Change::StageRegistration {
                generation,
                claim,
                fingerprint,
                identity,
                identity_evidence,
                exit_evidence,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::Enrolling
                    || p.hold.as_ref() != Some(claim)
                    || p.fingerprint != *fingerprint
                    || !nonzero(*identity)
                    || p.identity.is_some_and(|d| d != *identity)
                    || !valid_id(identity_evidence)
                    || !valid_id(exit_evidence)
                    || identity_evidence == exit_evidence
                    || identity_evidence == &e.evidence
                    || exit_evidence == &e.evidence
                    || self.evidence.contains(identity_evidence)
                    || self.evidence.contains(exit_evidence)
                {
                    return Err(Error::Review);
                }
                p.identity = Some(*identity);
                if matches!(&e.change, Change::StageRegistration { .. }) {
                    p.status = Status::RegistrationPending;
                    self.registration_pending
                        .insert(key.clone(), e.evidence.clone());
                    self.registration_receipts
                        .insert(key.clone(), e.evidence.clone());
                } else {
                    p.status = Status::Ready;
                    p.hold = None;
                }
                self.evidence.insert(identity_evidence.clone());
                self.evidence.insert(exit_evidence.clone());
            }
            Change::ActivateRegistration {
                generation,
                claim,
                staged,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::RegistrationPending
                    || p.hold.as_ref() != Some(claim)
                    || self.registration_pending.get(key) != Some(staged)
                    || p.identity.is_none()
                {
                    return Err(Error::Stale);
                }
                self.registration_pending.remove(key);
                p.status = Status::Ready;
                p.hold = None;
            }
            Change::Remove { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::LoggedOut
                    || p.hold.is_some()
                    || self.scoped.contains_key(key)
                    || self.parked.contains_key(key)
                    || self.retained_active.contains_key(key)
                    || self.registration_pending.contains_key(key)
                {
                    return Err(Error::State);
                }
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::Removed;
                // Keep tombstone and historical checkpoint reservations to
                // prevent reuse of old identities or native thread mappings.
            }
            Change::SwitchAccount {
                target,
                source_generation,
                target_generation,
                source,
                destination,
                selection_evidence,
                ..
            } => {
                let old = self.profiles.get(key).ok_or(Error::State)?;
                let new = self.profiles.get(target).ok_or(Error::State)?;
                if key == target
                    || !target.valid()
                    || key.owner != target.owner
                    || key.provider != "codex"
                    || target.provider != "codex"
                    || old.generation != *source_generation
                    || new.generation != *target_generation
                    || !matches!(
                        old.status,
                        Status::Ready | Status::Revoked | Status::LoggedOut | Status::Removed
                    )
                    || new.status != Status::Ready
                    || old.hold.is_some()
                    || new.hold.is_some()
                    || new.identity.is_none()
                    || old.policy != source.policy
                    || new.policy != destination.policy
                    || self.scoped.contains_key(key)
                    || self.scoped.contains_key(target)
                    || self.parked.contains_key(key)
                    || self.parked.contains_key(target)
                    || self.retained_active.contains_key(key)
                    || self.retained_active.contains_key(target)
                    || !source.valid()
                    || !destination.valid()
                    || source.thread == destination.thread
                    || source.history == destination.history
                    || source.generation.checked_add(1) != Some(destination.generation)
                    || self.switches.contains_key(&source.thread)
                    || self.switches.contains_key(&destination.thread)
                    || self
                        .switches
                        .values()
                        .any(|r| r.destination.thread == destination.thread)
                    || self
                        .checkpoints
                        .keys()
                        .any(|(_, t)| t == &destination.thread)
                    || self.checkpoints.iter().any(|((k, t), saved)| {
                        t == &source.thread && (k != key || saved.stamp != *source)
                    })
                    || !valid_id(selection_evidence)
                    || selection_evidence == &e.evidence
                    || self.evidence.contains(selection_evidence)
                {
                    return Err(Error::Review);
                }
                if let Some(prior) = self
                    .switches
                    .values()
                    .find(|r| r.destination.thread == source.thread)
                {
                    if &prior.target_key != key || !prior.destination.same_segment(source) {
                        return Err(Error::Stale);
                    }
                }
                if self.switches.len() >= 4096 {
                    return Err(Error::Limit);
                }
                self.switches.insert(
                    source.thread.clone(),
                    SwitchRecord {
                        source_key: key.clone(),
                        target_key: target.clone(),
                        source: source.clone(),
                        destination: destination.clone(),
                        target_generation: *target_generation,
                        evidence: e.evidence.clone(),
                    },
                );
                self.evidence.insert(selection_evidence.clone());
            }
            Change::Acquire {
                generation, run, ..
            } => {
                if self.scoped.contains_key(key) || self.checkpoints.keys().any(|(k, _)| k == key) {
                    return Err(Error::State);
                }
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::Ready
                    || p.hold.is_some()
                    || p.identity.is_none()
                    || !valid_id(run)
                    || self.runs.contains(run)
                {
                    return Err(Error::State);
                }
                p.status = Status::InUse;
                p.hold = Some(run.clone());
                self.runs.insert(run.clone());
            }
            Change::Release {
                generation, run, ..
            } => {
                if self.scoped.contains_key(key) {
                    return Err(Error::State);
                }
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::InUse
                    || p.hold.as_ref() != Some(run)
                {
                    return Err(Error::Stale);
                }
                p.status = Status::Ready;
                p.hold = None;
            }
            Change::AcquireScoped {
                generation,
                run,
                claim,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::Ready
                    || p.hold.is_some()
                    || p.identity.is_none()
                    || !valid_id(run)
                    || self.runs.contains(run)
                    || self.scoped.contains_key(key)
                    || !claim.stamp.valid()
                    || p.policy != claim.stamp.policy
                    || self.switches.contains_key(&claim.stamp.thread)
                {
                    return Err(Error::State);
                }
                if self.switches.values().any(|r| {
                    r.destination.thread == claim.stamp.thread
                        && (&r.target_key != key
                            || r.target_generation != *generation
                            || !r.destination.same_segment(&claim.stamp))
                }) {
                    return Err(Error::Stale);
                }
                let existing = self
                    .checkpoints
                    .get(&(key.clone(), claim.stamp.thread.clone()));
                match (existing, claim.previous) {
                    (None, None) => {
                        if self.checkpoints.len() >= 4096 {
                            return Err(Error::Limit);
                        }
                    }
                    (Some(old), Some(previous))
                        if old.checkpoint == previous
                            && old.stamp == claim.stamp
                            && old.profile_generation == *generation
                            && old.profile == p.profile
                            && Some(old.identity) == p.identity
                            && old.release == p.release => {}
                    _ => return Err(Error::Stale),
                }
                if self
                    .checkpoints
                    .keys()
                    .any(|(k, t)| k != key && t == &claim.stamp.thread)
                {
                    return Err(Error::Stale);
                }
                p.status = Status::InUse;
                p.hold = Some(run.clone());
                self.runs.insert(run.clone());
                self.scoped.insert(key.clone(), claim.clone());
            }
            Change::ReleaseCheckpoint {
                generation,
                run,
                saved,
                ..
            }
            | Change::ParkCheckpoint {
                generation,
                run,
                saved,
                ..
            } => {
                let child = match &e.change {
                    Change::ParkCheckpoint { child, .. } => Some(*child),
                    _ => None,
                };
                if child.is_some_and(|c| {
                    !c.valid()
                        || self.parked.values().any(|old| *old == c)
                        || self.retained_active.get(key).is_some_and(|old| *old != c)
                        || self
                            .retained_active
                            .iter()
                            .any(|(k, old)| k != key && *old == c)
                }) || self.parked.contains_key(key)
                {
                    return Err(Error::Review);
                }
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                let claim = self.scoped.get(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::InUse
                    || p.hold.as_ref() != Some(run)
                    || saved.run != *run
                    || saved.profile_generation != *generation
                    || saved.profile != p.profile
                    || Some(saved.identity) != p.identity
                    || saved.release != p.release
                    || !saved.valid()
                    || !claim.stamp.same_segment(&saved.stamp)
                    || p.policy != saved.stamp.policy
                    || [
                        &saved.mapping_evidence,
                        &saved.terminal_evidence,
                        &saved.checkpoint_evidence,
                    ]
                    .into_iter()
                    .any(|v| v == &e.evidence || self.evidence.contains(v))
                {
                    return Err(Error::Review);
                }
                let index = (key.clone(), saved.stamp.thread.clone());
                if let Some(old) = self.checkpoints.get(&index) {
                    if claim.previous != Some(old.checkpoint)
                        || saved.native != old.native
                        || saved.checkpoint == old.checkpoint
                    {
                        return Err(Error::Stale);
                    }
                } else if claim.previous.is_some() {
                    return Err(Error::Stale);
                }
                if self
                    .checkpoints
                    .iter()
                    .any(|(k, old)| k != &index && old.native == saved.native)
                {
                    return Err(Error::Stale);
                }
                if self.checkpoints.len() >= 4096 && !self.checkpoints.contains_key(&index) {
                    return Err(Error::Limit);
                }
                self.evidence.insert(saved.mapping_evidence.clone());
                self.evidence.insert(saved.terminal_evidence.clone());
                self.evidence.insert(saved.checkpoint_evidence.clone());
                self.checkpoints.insert(index, saved.clone());
                self.scoped.remove(key);
                self.retained_active.remove(key);
                if let Some(child) = child {
                    self.parked.insert(key.clone(), child);
                    p.status = Status::Parked; // keep the previous run's exclusive hold
                } else {
                    p.status = Status::Ready;
                    p.hold = None;
                }
            }
            Change::ReacquireParked {
                generation,
                previous_run,
                run,
                claim,
                child,
                review_evidence,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                let saved = self
                    .checkpoints
                    .get(&(key.clone(), claim.stamp.thread.clone()))
                    .ok_or(Error::Stale)?;
                if p.generation != *generation
                    || p.status != Status::Parked
                    || p.hold.as_ref() != Some(previous_run)
                    || self.parked.get(key) != Some(child)
                    || self.scoped.contains_key(key)
                    || !valid_id(run)
                    || self.runs.contains(run)
                    || saved.run != *previous_run
                    || saved.stamp != claim.stamp
                    || claim.previous != Some(saved.checkpoint)
                    || saved.profile_generation != *generation
                    || saved.profile != p.profile
                    || Some(saved.identity) != p.identity
                    || saved.release != p.release
                    || saved.stamp.policy != p.policy
                    || review_evidence.as_ref().is_some_and(|id| {
                        !valid_id(id) || id == &e.evidence || self.evidence.contains(id)
                    })
                {
                    return Err(Error::Stale);
                }
                if let Some(id) = review_evidence {
                    self.evidence.insert(id.clone());
                }
                self.parked.remove(key);
                self.retained_active.insert(key.clone(), *child);
                self.scoped.insert(key.clone(), claim.clone());
                self.runs.insert(run.clone());
                p.status = Status::InUse;
                p.hold = Some(run.clone());
            }
            Change::ReleaseParked {
                generation,
                run,
                child,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::Parked
                    || p.hold.as_ref() != Some(run)
                    || self.parked.get(key) != Some(child)
                    || self.scoped.contains_key(key)
                {
                    return Err(Error::Stale);
                }
                self.parked.remove(key);
                p.status = Status::Ready;
                p.hold = None;
            }
            Change::Revoke { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || matches!(
                        p.status,
                        Status::Revoked | Status::LoggingOut | Status::LoggedOut | Status::Removed
                    )
                {
                    return Err(Error::Stale);
                }
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::Revoked; // keep outstanding hold
            }
            Change::Fence { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.hold.is_none()
                    || !matches!(
                        p.status,
                        Status::Enrolling
                            | Status::RegistrationPending
                            | Status::InUse
                            | Status::Parked
                    )
                {
                    return Err(Error::State);
                }
                p.status = Status::Uncertain;
            }
            Change::BeginLogout { generation, .. } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::Revoked
                    || p.hold.is_some()
                    || p.identity.is_none()
                {
                    return Err(Error::State);
                }
                p.status = Status::LoggingOut;
                p.hold = Some(e.evidence.clone());
            }
            Change::FinishLogout {
                generation, claim, ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.status != Status::LoggingOut
                    || p.hold.as_ref() != Some(claim)
                {
                    return Err(Error::Stale);
                }
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::LoggedOut;
                p.hold = None;
            }
            Change::RecoverScoped {
                generation,
                run,
                stamp,
                physical,
                effects,
                registry,
                history_review,
                history,
                workspace,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                let claim = self.scoped.get(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || p.hold.as_ref() != Some(run)
                    || !matches!(
                        p.status,
                        Status::InUse | Status::Uncertain | Status::Revoked
                    )
                    || &claim.stamp != stamp
                    || !nonzero(*history)
                    || !nonzero(*workspace)
                    || self.parked.contains_key(key)
                {
                    return Err(Error::Stale);
                }
                let ids = [physical, effects, registry, history_review];
                if ids.iter().enumerate().any(|(i, id)| {
                    !valid_id(id)
                        || *id == &e.evidence
                        || self.evidence.contains(*id)
                        || ids[..i].contains(id)
                }) {
                    return Err(Error::Review);
                }
                for id in ids {
                    self.evidence.insert(id.clone());
                }
                // Failed reservations never restore native permissions or a
                // previous credential generation, even if no child spawned.
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = Status::Revoked;
                p.hold = None;
                self.scoped.remove(key);
                self.retained_active.remove(key);
            }
            Change::Reconcile {
                generation,
                logged_out,
                ..
            } => {
                let p = self.profiles.get_mut(key).ok_or(Error::State)?;
                if p.generation != *generation
                    || !matches!(
                        p.status,
                        Status::Revoked | Status::Uncertain | Status::LoggingOut
                    )
                {
                    return Err(Error::State);
                }
                // Reconciliation cannot re-enable a revoked or uncertain
                // generation. A fresh enrollment is a separate reviewed slot.
                p.generation = p.generation.checked_add(1).ok_or(Error::Limit)?;
                p.status = if *logged_out {
                    Status::LoggedOut
                } else {
                    Status::Revoked
                };
                p.hold = None;
                self.scoped.remove(key);
                self.parked.remove(key);
                self.retained_active.remove(key);
                self.registration_pending.remove(key);
            }
        }
        self.evidence.insert(e.evidence.clone());
        self.sequence = e.sequence;
        self.now = e.at_ms;
        Ok(())
    }
}
fn hash(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
fn encoded<T: Serialize>(v: &T) -> Result<Vec<u8>, Error> {
    let b = serde_json::to_vec(v).map_err(|_| Error::Integrity)?;
    if b.len() > MAX_LINE {
        return Err(Error::Limit);
    }
    Ok(b)
}
fn verify_path(path: &Path) -> Result<(), Error> {
    if !path.is_absolute()
        || fs::symlink_metadata(path)
            .map_err(|_| Error::Path)?
            .file_type()
            .is_symlink()
        || !fs::metadata(path).map_err(|_| Error::Path)?.is_file()
    {
        return Err(Error::Path);
    }
    Ok(())
}
// Replay the entire bounded chain on the already locked handle. The
// recovery path uses the same canonical record checks as initial open.
fn replay_journal(
    file: &mut File,
    expected_journal: Digest,
) -> Result<(State, Digest, u64, Option<Entry>), Error> {
    file.seek(SeekFrom::Start(0)).map_err(|_| Error::Io)?;
    let mut bytes = Vec::new();
    (&mut *file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io)?;
    if bytes.len() as u64 > MAX_BYTES || bytes.last() != Some(&b'\n') {
        return Err(Error::Integrity);
    }
    let mut lines = bytes[..bytes.len() - 1].split(|b| *b == b'\n');
    let raw = lines.next().ok_or(Error::Integrity)?;
    if raw.len() > MAX_LINE {
        return Err(Error::Limit);
    }
    let header: Header = serde_json::from_slice(raw).map_err(|_| Error::Integrity)?;
    if header.version != 1 || header.journal != expected_journal || encoded(&header)? != raw {
        return Err(Error::Integrity);
    }
    let mut tail = hash(raw);
    let mut state = State::default();
    let mut last = None;
    for line in lines {
        if line.len() > MAX_LINE {
            return Err(Error::Limit);
        }
        let r: Record = serde_json::from_slice(line).map_err(|_| Error::Integrity)?;
        if r.entry.previous != tail
            || r.checksum != hash(&encoded(&r.entry)?)
            || encoded(&r)? != line
        {
            return Err(Error::Integrity);
        }
        state.apply(&r.entry).map_err(|_| Error::Integrity)?;
        tail = r.checksum;
        last = Some(r.entry);
    }
    file.seek(SeekFrom::End(0)).map_err(|_| Error::Io)?;
    Ok((state, tail, bytes.len() as u64, last))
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
    // Never reconstruct live process ownership from disk after restart.
    live_parks: BTreeMap<Key, ParkIdentity>,
    journal_id: Digest,
    recovery_path: Option<PathBuf>,
    last: Option<Entry>,
    #[cfg(target_os = "linux")]
    private_binding: Option<(PathBuf, u32)>,
}
impl Journal {
    /// Explicit initialization only, never overwrite. The host must persist
    /// the expected journal ID and ensure directory durability before use.
    pub fn create(path: &Path, journal: Digest) -> Result<Self, Error> {
        if !path.is_absolute() || !nonzero(journal) {
            return Err(Error::Path);
        }
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        let header = encoded(&Header {
            version: 1,
            journal,
        })?;
        let tail = hash(&header);
        file.write_all(&header)
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all())
            .map_err(|_| Error::Uncertain)?;
        Ok(Self {
            file,
            state: State::default(),
            tail,
            length: header.len() as u64 + 1,
            poisoned: false,
            live_parks: BTreeMap::new(),
            journal_id: journal,
            recovery_path: None,
            last: None,
            #[cfg(target_os = "linux")]
            private_binding: None,
        })
    }
    pub fn open(path: &Path, expected_journal: Digest) -> Result<Self, Error> {
        verify_path(path)?;
        if !nonzero(expected_journal) {
            return Err(Error::Review);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        let (state, tail, length, last) = replay_journal(&mut file, expected_journal)?;
        Ok(Self {
            file,
            state,
            tail,
            length,
            poisoned: false,
            live_parks: BTreeMap::new(),
            journal_id: expected_journal,
            recovery_path: Some(path.to_path_buf()),
            last,
            #[cfg(target_os = "linux")]
            private_binding: None,
        })
    }
    fn healthy(&self) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Uncertain); }
        #[cfg(target_os = "linux")]
        if let Some((path, uid)) = &self.private_binding {
            self.verify_private_handle(path, *uid)?;
        }
        Ok(())
    }
    fn append(&mut self, now: u64, evidence: &EvidenceId, change: Change) -> Result<(), Error> {
        self.healthy()?;
        let entry = Entry {
            sequence: self.state.sequence.checked_add(1).ok_or(Error::Limit)?,
            previous: self.tail,
            at_ms: now,
            evidence: evidence.as_str().into(),
            change,
        };
        let mut candidate = self.state.clone();
        candidate.apply(&entry)?;
        let checksum = hash(&encoded(&entry)?);
        let bytes = encoded(&Record { entry, checksum })?;
        let length = self
            .length
            .checked_add(bytes.len() as u64 + 1)
            .ok_or(Error::Limit)?;
        if length > MAX_BYTES {
            return Err(Error::Limit);
        }
        // Never allow a caller to repeat an ambiguous partial append.
        self.poisoned = true;
        if self.file.metadata().map_err(|_| Error::Uncertain)?.len() != self.length {
            return Err(Error::Uncertain);
        }
        self.file
            .write_all(&bytes)
            .and_then(|_| self.file.write_all(b"\n"))
            .and_then(|_| self.file.sync_all())
            .map_err(|_| Error::Uncertain)?;
        self.state = candidate;
        self.tail = checksum;
        self.length = length;
        self.recovery_path = None;
        self.last = None;
        #[cfg(target_os = "linux")]
        if let Some((path, uid)) = &self.private_binding {
            self.verify_private_handle(path, *uid).map_err(|_| Error::Uncertain)?;
        }
        self.poisoned = false;
        Ok(())
    }
    /// Product Linux host checks the actual locked handle against the
    /// private canonical pathname, not just a pre-open path observation.
    #[cfg(target_os = "linux")]
    pub fn check_private_path(&self, path: &Path, uid: u32) -> Result<(), Error> {
        self.healthy()?;
        self.verify_private_handle(path, uid)
    }
    /// Latch the product path for every later healthy/append/anchor check.
    /// No rebinding to a substitute pathname after activation.
    #[cfg(target_os = "linux")]
    pub fn bind_private_path(&mut self, path: &Path, uid: u32) -> Result<(), Error> {
        self.check_private_path(path, uid)?;
        if let Some((bound, owner)) = &self.private_binding {
            if bound != path || *owner != uid { return Err(Error::Path); }
        } else {
            self.private_binding = Some((path.to_owned(), uid));
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    fn verify_private_handle(&self, path: &Path, uid: u32) -> Result<(), Error> {
        use std::os::unix::fs::MetadataExt;
        let parent = path.parent().ok_or(Error::Path)?;
        if !path.is_absolute()
            || std::fs::canonicalize(parent).map_err(|_| Error::Path)? != parent
            || std::fs::canonicalize(path).map_err(|_| Error::Path)? != path
        { return Err(Error::Path); }
        let dir = std::fs::metadata(parent).map_err(|_| Error::Path)?;
        let named = std::fs::symlink_metadata(path).map_err(|_| Error::Path)?;
        let held = self.file.metadata().map_err(|_| Error::Io)?;
        if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o077 != 0
            || !named.is_file() || !held.is_file() || held.uid() != uid
            || held.mode() & 0o077 != 0 || held.nlink() != 1
            || named.dev() != held.dev() || named.ino() != held.ino()
            || named.len() != held.len() || held.len() != self.length
        { return Err(Error::Path); }
        Ok(())
    }
    pub fn view(&self, account: &AccountKey) -> Result<Option<View>, Error> {
        self.healthy()?;
        Ok(self.state.profiles.get(&Key::from(account)).map(View::from))
    }
    /// Exact stage receipt retained across activation and journal replay.
    /// A legacy Register entry deliberately has no central staged receipt.
    /// Caller must still compare the independent central record and fresh
    /// native identity; this is not a grant or an activation operation.
    pub fn published_registration_receipt(
        &self,
        store: &mut impl AnchorStore,
        account: &AccountKey,
    ) -> Result<Option<EvidenceId>, Error> {
        self.require_published(store)?;
        self.state
            .registration_receipts
            .get(&Key::from(account))
            .map(|s| EvidenceId::parse(s).map_err(|_| Error::Integrity))
            .transpose()
    }
    /// Exact published pending registration, for independent recovery only.
    /// No state transition or permission is granted by this read.
    pub fn pending_registration_review(
        &self,
        store: &mut impl AnchorStore,
        account: &AccountKey,
    ) -> Result<Option<(View, EvidenceId, EvidenceId, Anchor)>, Error> {
        let anchor = self.require_published(store)?;
        let key = Key::from(account);
        let Some(p) = self.state.profiles.get(&key) else {
            return Ok(None);
        };
        if p.status != Status::RegistrationPending {
            return Ok(None);
        }
        let claim = p.hold.as_ref().ok_or(Error::Integrity)?;
        let staged = self
            .state
            .registration_pending
            .get(&key)
            .ok_or(Error::Integrity)?;
        if self.state.registration_receipts.get(&key) != Some(staged) || p.identity.is_none() {
            return Err(Error::Integrity);
        }
        Ok(Some((
            View::from(p),
            EvidenceId::parse(claim).map_err(|_| Error::Integrity)?,
            EvidenceId::parse(staged).map_err(|_| Error::Integrity)?,
            anchor,
        )))
    }
    /// Owner-scoped, bounded public metadata. Never expose native identity,
    /// profile path/hash, credentials, or another owner's account IDs.
    /// Removed tombstones are not listed; a row is not a broker grant.
    pub fn list_accounts(
        &self,
        store: &mut impl AnchorStore,
        owner: &OwnerId,
        after: Option<&AccountId>,
        limit: usize,
    ) -> Result<Vec<AccountSummary>, Error> {
        self.require_published(store)?;
        if limit == 0 || limit > 64 {
            return Err(Error::Limit);
        }
        self.state
            .profiles
            .iter()
            .filter(|(k, p)| {
                k.owner == owner.as_str()
                    && k.provider == "codex"
                    && p.status != Status::Removed
                    && after.is_none_or(|a| k.account.as_str() > a.as_str())
            })
            .take(limit)
            .map(|(k, p)| {
                Ok(AccountSummary {
                    account: AccountId::parse(&k.account).map_err(|_| Error::Integrity)?,
                    generation: p.generation,
                    status: p.status,
                    held: p.hold.is_some(),
                })
            })
            .collect()
    }
    /// Reconcile the independent account-registry uniqueness rule with the
    /// existing journal. A live or unresolved slot reserves its native
    /// identity; only a fully Removed tombstone releases it. Scope the
    /// comparison to the exact owner and provider, never the display name.
    /// This is a prospective admission check, not a replay/schema change.
    pub(crate) fn review_registration_identity(
        &self,
        account: &AccountKey,
        identity: Digest,
    ) -> Result<(), Error> {
        self.healthy()?;
        if !nonzero(identity) {
            return Err(Error::Review);
        }
        let key = Key::from(account);
        if self.state.profiles.iter().any(|(other, profile)| {
            other != &key
                && other.owner == key.owner
                && other.provider == key.provider
                && profile.status != Status::Removed
                && profile.identity == Some(identity)
        }) {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// Called by the onboarding host BEFORE spawning the child. Profile
    /// identity/path ownership must already have been independently reviewed.
    pub fn reserve_onboarding(
        &mut self,
        p: &Prepared,
        claim: &EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        let r = p.review();
        if now < r.observed_ms
            || now >= r.expires_ms
            || !r.confirmed
            || !r.principal_local
            || !r.fresh_exclusive_profile
            || !r.no_active_runs
            || !r.official_config_verified
            || claim == &r.evidence
        {
            return Err(Error::Review);
        }
        if let Some(identity) = r.expected_identity {
            self.review_registration_identity(&r.account, identity)?;
        }
        self.append(
            now,
            claim,
            Change::Enroll {
                key: Key::from(&r.account),
                profile: r.profile_root,
                release: r.release,
                schema: r.schema,
                policy: r.policy_revision,
                fingerprint: p.fingerprint(),
                expected_identity: r.expected_identity,
            },
        )
    }
    pub fn commit_onboarding(
        &mut self,
        store: &mut impl AnchorStore,
        p: &Prepared,
        claim: &EvidenceId,
        now: u64,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.reserve_onboarding(p, claim, now)?;
        self.publish_current(store, previous)
    }
    pub fn check_onboarding(
        &self,
        p: &Prepared,
        claim: &EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        self.healthy()?;
        let r = p.review();
        let slot = self
            .state
            .profiles
            .get(&Key::from(&r.account))
            .ok_or(Error::State)?;
        if now < self.state.now
            || now >= r.expires_ms
            || slot.status != Status::Enrolling
            || slot.fingerprint != p.fingerprint()
            || slot.hold.as_deref() != Some(claim.as_str())
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Fence the exact onboarding claim, including after its deadline.
    /// No generic profile-level fence from a stale browser or child event.
    pub fn commit_onboarding_uncertain(
        &mut self,
        store: &mut impl AnchorStore,
        p: &Prepared,
        claim: &EvidenceId,
        now: u64,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        let key = Key::from(&p.review().account);
        let slot = self.state.profiles.get(&key).ok_or(Error::State)?;
        if !matches!(slot.status, Status::Enrolling | Status::RegistrationPending)
            || slot.fingerprint != p.fingerprint()
            || slot.hold.as_deref() != Some(claim.as_str())
            || evidence == claim
        {
            return Err(Error::Stale);
        }
        let generation = slot.generation;
        self.append(now, evidence, Change::Fence { key, generation })?;
        self.publish_current(store, previous)
    }

    /// Requires the actual non-clone receipt from LoginProcess::finish and
    /// independent central registry commit evidence. This local row alone
    /// cannot authorize any provider use. Cross-store atomicity belongs to
    /// the host; ambiguity must leave the profile fenced.
    pub fn register(
        &mut self,
        r: Registration,
        registry_commit: &EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        self.review_registration_identity(r.receipt.account(), r.receipt.identity())?;
        let key = Key::from(r.receipt.account());
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if r.receipt.profile_root() != p.profile
            || r.receipt.release() != p.release
            || r.receipt.schema() != p.schema
            || r.receipt.policy_revision() != p.policy
            || r.receipt.verified_ms() > now
            || now.saturating_sub(r.receipt.verified_ms()) >= MAX_TTL_MS
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            registry_commit,
            Change::Register {
                key,
                generation: p.generation,
                claim: r.claim.as_str().into(),
                fingerprint: r.fingerprint,
                identity: r.receipt.identity(),
                identity_evidence: r.receipt.evidence().as_str().into(),
                exit_evidence: r.exit_evidence.as_str().into(),
            },
        )
    }

    /// Stage the verified receipt but retain the hold until the central
    /// registry confirms this exact published anchor. No inference admission
    /// is possible from RegistrationPending, including after a restart.
    pub fn commit_registration(
        &mut self,
        store: &mut impl AnchorStore,
        r: Registration,
        registry_commit: &EvidenceId,
        now: u64,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.review_registration_identity(r.receipt.account(), r.receipt.identity())?;
        let key = Key::from(r.receipt.account());
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if r.receipt.profile_root() != p.profile
            || r.receipt.release() != p.release
            || r.receipt.schema() != p.schema
            || r.receipt.policy_revision() != p.policy
            || r.receipt.verified_ms() > now
            || now.saturating_sub(r.receipt.verified_ms()) >= MAX_TTL_MS
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            registry_commit,
            Change::StageRegistration {
                key,
                generation: p.generation,
                claim: r.claim.as_str().into(),
                fingerprint: r.fingerprint,
                identity: r.receipt.identity(),
                identity_evidence: r.receipt.evidence().as_str().into(),
                exit_evidence: r.exit_evidence.as_str().into(),
            },
        )?;
        self.publish_current(store, previous)
    }
    pub fn commit_activation(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &ActivationReview,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        if review.anchor != previous
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || !review.registry_verified
            || !review.native_profile_verified
            || !review.no_live_workers
        {
            return Err(Error::Review);
        }
        let identity = self.state.profiles
            .get(&Key::from(&review.account))
            .and_then(|profile| profile.identity)
            .ok_or(Error::Review)?;
        self.review_registration_identity(&review.account, identity)?;
        self.append(
            now,
            &review.evidence,
            Change::ActivateRegistration {
                key: Key::from(&review.account),
                generation: review.generation,
                claim: review.claim.as_str().into(),
                staged: review.staged.as_str().into(),
            },
        )?;
        self.publish_current(store, previous)
    }
    /// Logical removal only after native logout and independently reviewed
    /// physical profile/credential cleanup. Retain the tombstone.
    pub fn commit_remove(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &RemovalReview,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        if review.anchor != previous
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || !review.confirmed
            || !review.registry_removed
            || !review.credentials_removed
            || !review.profile_cleanup_verified
            || !review.no_live_workers
            || !review.effects_resolved
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::Remove {
                key: Key::from(&review.account),
                generation: review.generation,
            },
        )?;
        self.publish_current(store, previous)
    }

    /// Explicit account selection only. No ranking by usage, fallback or
    /// quota-based rotation. The central account registry and broker must
    /// separately verify the current generation, workspace and permissions.
    pub fn acquire(&mut self, now: u64, review: &SelectionReview) -> Result<(), Error> {
        let key = self.check_selection(now, review)?;
        self.append(
            now,
            &review.evidence,
            Change::Acquire {
                key,
                generation: review.generation,
                run: review.run.as_str().into(),
            },
        )
    }
    fn check_selection(&self, now: u64, review: &SelectionReview) -> Result<Key, Error> {
        self.healthy()?;
        let key = Key::from(&review.snapshot.key);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if now < self.state.now
            || review.snapshot.key.provider.as_str() != "codex"
            || review.snapshot.scope != review.scope
            || review.scope.owner != review.snapshot.key.owner
            || review.snapshot.billing != Billing::Subscription
            || review.snapshot.state != AccountState::Active
            || now >= review.snapshot.valid_until_ms
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || p.profile != review.profile
            || p.identity != Some(review.identity)
            || p.release != review.release
            || p.policy != review.policy
            || p.generation != review.generation
            || !review.confirmed
            || !review.registry_verified
            || !review.official_route_verified
            || !review.zero_additional_api_cost
        {
            return Err(Error::Review);
        }
        Ok(key)
    }
    /// Metadata-only review for selection in the canonical daemon. No
    /// admission, reservation, process launch or provider request.
    pub fn review_idle_selection(
        &self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &SelectionReview,
    ) -> Result<(), Error> {
        self.require_published(store)?;
        let key = self.check_selection(now, review)?;
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if p.status != Status::Ready
            || p.hold.is_some()
            || self.state.scoped.contains_key(&key)
            || self.state.parked.contains_key(&key)
            || self.state.retained_active.contains_key(&key)
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// Prove that this is a genuinely new native opening, including the
    /// exact destination of a published no-transfer account switch. An
    /// arbitrary Handoff/Fork/Move is not a switch proof.
    pub fn review_fresh_opening(
        &self,store:&mut impl AnchorStore,segment:&Segment,profile_generation:u64,
    )->Result<(),Error>{
        self.require_published(store)?;
        let stamp=Stamp::from_segment(segment).ok_or(Error::Review)?;
        let key=Key::from(&segment.thread.binding().selection().account);
        let profile=self.state.profiles.get(&key).ok_or(Error::State)?;
        if profile.generation!=profile_generation
            ||self.state.switches.contains_key(&stamp.thread)
            ||self.state.checkpoints.keys().any(|(_,t)|t==&stamp.thread){
            return Err(Error::Stale);
        }
        match segment.thread.origin(){
            crate::ThreadOrigin::New if segment.generation==1=>{
                if self.state.switches.values().any(|r|r.destination.thread==stamp.thread){
                    return Err(Error::Stale);
                }
            }
            crate::ThreadOrigin::Handoff{previous,review}=>{
                let saved=self.state.switches.get(previous.as_str()).ok_or(Error::Review)?;
                if saved.evidence!=review.as_str()||saved.target_key!=key
                    ||saved.target_generation!=profile_generation||saved.destination!=stamp
                    ||saved.source.generation.checked_add(1)!=Some(segment.generation){
                    return Err(Error::Stale);
                }
            }
            _=>return Err(Error::Review),
        }
        Ok(())
    }

    /// Switch the current Codex conversation to a different explicit
    /// account, without copying any old native state or messages.
    /// Stage Book first, then append+publish; never expose the new segment
    /// on a failed publication. A successful switch is not a run grant.
    pub fn commit_manual_switch(
        &mut self,
        store: &mut impl AnchorStore,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        review: &ManualSwitchReview,
        negotiated: &Negotiated,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        let (source_key, target_key, source, destination) =
            self.check_manual_switch(pool, now, review, negotiated)?;
        let candidate = book
            .stage_account_switch(pool, now, review.handoff.clone())
            .map_err(|_| Error::Review)?;
        self.append(
            now,
            &review.handoff.evidence,
            Change::SwitchAccount {
                key: source_key,
                target: target_key,
                source_generation: review.source_generation,
                target_generation: review.target.generation,
                source,
                destination,
                selection_evidence: review.target.evidence.as_str().into(),
            },
        )?;
        let next = self.publish_current(store, previous)?;
        *book = candidate;
        Ok(next)
    }

    /// Restore the exact published switch after a crash between journal
    /// publication and Book replacement. Requires fresh authority, the
    /// original handoff identity and the exact authoritative old segment.
    /// It never restores a worker, grants a run or repeats a provider RPC.
    pub fn recover_manual_switch(
        &self,
        store: &mut impl AnchorStore,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        review: &ManualSwitchReview,
        negotiated: &Negotiated,
    ) -> Result<(), Error> {
        self.require_published(store)?;
        let (source_key, target_key, source, destination) =
            self.check_manual_switch(pool, now, review, negotiated)?;
        let saved = self
            .state
            .switches
            .get(&source.thread)
            .ok_or(Error::State)?;
        if saved.source_key != source_key
            || saved.target_key != target_key
            || saved.source != source
            || saved.destination != destination
            || saved.target_generation != review.target.generation
            || saved.evidence != review.handoff.evidence.as_str()
            || self.state.switches.contains_key(&destination.thread)
            || self
                .state
                .evidence
                .contains(review.target.evidence.as_str())
            || self
                .state
                .checkpoints
                .keys()
                .any(|(_, t)| t == &destination.thread)
        {
            return Err(Error::Stale);
        }
        let candidate = book
            .stage_account_switch(pool, now, review.handoff.clone())
            .map_err(|_| Error::Review)?;
        *book = candidate;
        Ok(())
    }

    fn check_manual_switch(
        &self,
        pool: &mut Pool,
        now: u64,
        review: &ManualSwitchReview,
        negotiated: &Negotiated,
    ) -> Result<(Key, Key, Stamp, Stamp), Error> {
        let h = &review.handoff;
        if h.kind != Kind::Switch
            || !h.confirmed
            || !h.selected.is_empty()
            || review.observed_ms > now
            || now >= h.expires_ms
            || h.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || !review.source_history_verified
            || !review.empty_target_verified
            || !review.no_live_workers
            || h.evidence == review.target.evidence
        {
            return Err(Error::Review);
        }
        let a = h.source.thread.binding().selection();
        let b = h.target.thread.binding().selection();
        let source_key = Key::from(&a.account);
        let target_key = self.check_selection(now, &review.target)?;
        let old = self.state.profiles.get(&source_key).ok_or(Error::State)?;
        let new = self.state.profiles.get(&target_key).ok_or(Error::State)?;
        if a.scope != b.scope
            || b.scope != review.target.scope
            || b.account != review.target.snapshot.key
            || a.account == b.account
            || old.generation != review.source_generation
            || !matches!(
                old.status,
                Status::Ready | Status::Revoked | Status::LoggedOut | Status::Removed
            )
            || old.hold.is_some()
            || new.hold.is_some()
            || new.status != Status::Ready
            || self.state.scoped.contains_key(&source_key)
            || self.state.scoped.contains_key(&target_key)
            || self.state.parked.contains_key(&source_key)
            || self.state.parked.contains_key(&target_key)
            || self.state.retained_active.contains_key(&source_key)
            || self.state.retained_active.contains_key(&target_key)
            || h.target.policy_revision != review.target.policy
            || h.source.history == h.target.history
        {
            return Err(Error::Review);
        }
        h.target
            .thread
            .binding()
            .revalidate(&review.target.snapshot, negotiated, now)
            .map_err(|_| Error::Stale)?;
        pool.advance(now).map_err(|_| Error::Review)?;
        if pool.views().iter().any(|w| {
            let account = &w.thread.binding().selection().account;
            account == &a.account || account == &b.account
        }) || pool.retired().any(|r| {
            r.reconciliation.is_none() && (r.account == a.account || r.account == b.account)
        }) {
            return Err(Error::Busy);
        }
        Ok((
            source_key,
            target_key,
            Stamp::from_segment(&h.source).ok_or(Error::Review)?,
            Stamp::from_segment(&h.target).ok_or(Error::Review)?,
        ))
    }

    /// Persist the initial scoped intent and publish its anchor before
    /// any admission/spawn. An ambiguous publication is not rolled back.
    pub fn commit_acquire(
        &mut self,
        now: u64,
        store: &mut impl AnchorStore,
        review: &SelectionReview,
        segment: &Segment,
        previous_checkpoint: Option<Digest>,
    ) -> Result<Anchor, Error> {
        let previous = store.current()?;
        let next =
            self.acquire_checkpointed(now, previous, review, segment, previous_checkpoint)?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }
    /// Durable intent before admission/spawn; exact old checkpoint required
    /// for known threads. Legacy acquire cannot bypass this after first save.
    pub fn acquire_checkpointed(
        &mut self,
        now: u64,
        anchor: Anchor,
        review: &SelectionReview,
        segment: &Segment,
        previous: Option<Digest>,
    ) -> Result<Anchor, Error> {
        if self.anchor()? != anchor {
            return Err(Error::Stale);
        }
        let key = self.check_selection(now, review)?;
        let selected = segment.thread.binding().selection();
        let stamp = Stamp::from_segment(segment).ok_or(Error::Review)?;
        if selected.account != review.snapshot.key
            || selected.scope != review.scope
            || stamp.policy != review.policy
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::AcquireScoped {
                key,
                generation: review.generation,
                run: review.run.as_str().into(),
                claim: Claim { stamp, previous },
            },
        )?;
        self.anchor()
    }
    /// Revalidate the exact published scoped claim before bootstrap I/O.
    /// No worker ID is inferred from disk; the caller checks the live Pool.
    pub(crate) fn check_reserved_start(
        &self,
        store: &mut impl AnchorStore,
        anchor: Anchor,
        now: u64,
        review: &SelectionReview,
        segment: &Segment,
    ) -> Result<(), Error> {
        if self.require_published(store)? != anchor {
            return Err(Error::Stale);
        }
        let key = self.check_selection(now, review)?;
        self.check_run(&review.snapshot.key, review.generation, &review.run)?;
        let claim = self.state.scoped.get(&key).ok_or(Error::Review)?;
        if Stamp::from_segment(segment).as_ref() != Some(&claim.stamp)
            || self.state.switches.contains_key(&claim.stamp.thread)
            || self.state.retained_active.contains_key(&key)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub fn check_run(
        &self,
        account: &AccountKey,
        generation: u64,
        run: &RunId,
    ) -> Result<(), Error> {
        self.healthy()?;
        let p = self
            .state
            .profiles
            .get(&Key::from(account))
            .ok_or(Error::State)?;
        if p.status != Status::InUse
            || p.generation != generation
            || p.hold.as_deref() != Some(run.as_str())
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Host implementation helper for pinned polling. A current journal
    /// hold is necessary but does not replace the central broker/registry,
    /// authenticated schema, OS isolation or entitlement review.
    pub fn check_active_auth(
        &self,
        generation: u64,
        review: &crate::codex::wire_v2::auth_events::ActiveReview<'_>,
    ) -> Result<(), Error> {
        let account = &review.thread.binding().selection().account;
        self.check_run(account, generation, &review.lease.run)?;
        let p = self
            .state
            .profiles
            .get(&Key::from(account))
            .ok_or(Error::State)?;
        if account.provider.as_str() != "codex"
            || review.now_ms < self.state.now
            || review.now_ms >= review.lease.deadline_ms
            || p.profile != review.profile
            || p.identity != Some(review.identity)
            || p.release != review.release
            || p.policy != review.policy
        {
            return Err(Error::Review);
        }
        Ok(())
    }
    /// Fail-closed durable fence for the exact run; stale run observations
    /// cannot fence a newer hold at the same credential generation.
    pub fn fence_run(
        &mut self,
        now: u64,
        account: &AccountKey,
        generation: u64,
        run: &RunId,
        evidence: &EvidenceId,
    ) -> Result<(), Error> {
        self.check_run(account, generation, run)?;
        self.fence(now, account, generation, evidence)
    }
    pub fn release(&mut self, now: u64, review: &ReleaseReview) -> Result<(), Error> {
        if !review.exit_verified || !review.effects_resolved || !review.checkpoint_verified {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::Release {
                key: Key::from(&review.account),
                generation: review.generation,
                run: review.run.as_str().into(),
            },
        )
    }
    /// Atomically persist the exact Book checkpoint and release the scoped
    /// run only after independent exit/effects/authoritative history review.
    pub fn release_checkpointed(
        &mut self,
        now: u64,
        anchor: Anchor,
        review: &ReleaseReview,
        book: &Book,
        thread: &ThreadId,
    ) -> Result<Anchor, Error> {
        if self.anchor()? != anchor {
            return Err(Error::Stale);
        }
        if !review.exit_verified || !review.effects_resolved || !review.checkpoint_verified {
            return Err(Error::Review);
        }
        let (key, saved) = self.saved_checkpoint(
            &review.account,
            review.generation,
            &review.run,
            book,
            thread,
        )?;
        self.append(
            now,
            &review.evidence,
            Change::ReleaseCheckpoint {
                key,
                generation: review.generation,
                run: review.run.as_str().into(),
                saved,
            },
        )?;
        self.anchor()
    }

    fn saved_checkpoint(
        &self,
        account: &AccountKey,
        generation: u64,
        run: &RunId,
        book: &Book,
        thread: &ThreadId,
    ) -> Result<(Key, Saved), Error> {
        self.check_run(account, generation, run)?;
        let c = book
            .completed_checkpoint(thread, run)
            .ok_or(Error::Review)?;
        let key = Key::from(account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        let claim = self.state.scoped.get(&key).ok_or(Error::State)?;
        if &c.segment.thread.binding().selection().account != account
            || Stamp::from_segment(&c.pending.segment).as_ref() != Some(&claim.stamp)
            || c.native.thread != *thread
            || c.native.history != c.segment.history
        {
            return Err(Error::Review);
        }
        let saved = Saved {
            stamp: Stamp::from_segment(&c.segment).ok_or(Error::Review)?,
            profile_generation: generation,
            profile: c.native.profile,
            identity: c.native.identity,
            release: p.release,
            native: c.native.native,
            checkpoint: c.native.checkpoint,
            run: run.as_str().into(),
            mapping_evidence: c.native.evidence.as_str().into(),
            terminal_evidence: c.terminal.as_str().into(),
            checkpoint_evidence: c.evidence.as_str().into(),
        };
        Ok((key, saved))
    }

    /// Save a completed checkpoint without releasing physical ownership.
    /// The caller must verify the live child and publish the returned anchor
    /// before admitting any subsequent provider effect.
    pub fn park_checkpointed(
        &mut self,
        now: u64,
        anchor: Anchor,
        review: &ParkReview,
        book: &Book,
        thread: &ThreadId,
    ) -> Result<Anchor, Error> {
        if self.anchor()? != anchor || !review.current(now) {
            return Err(Error::Review);
        }
        let (key, saved) = self.saved_checkpoint(
            &review.account,
            review.generation,
            &review.run,
            book,
            thread,
        )?;
        let completed = book
            .completed_checkpoint(thread, &review.run)
            .ok_or(Error::Review)?;
        if completed.pending.worker.epoch != review.child.worker_epoch
            || completed.pending.worker.id != review.child.worker_id
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::ParkCheckpoint {
                key: key.clone(),
                generation: review.generation,
                run: review.run.as_str().into(),
                saved,
                child: review.child,
            },
        )?;
        self.live_parks.insert(key, review.child);
        self.anchor()
    }

    /// Reacquire only a child parked by this live journal instance. Reopen
    /// restores the hold but never permits reattachment to an orphan.
    pub fn reacquire_parked(
        &mut self,
        now: u64,
        anchor: Anchor,
        selection: &SelectionReview,
        review: &ParkReview,
        segment: &Segment,
        checkpoint: Digest,
    ) -> Result<Anchor, Error> {
        if self.anchor()? != anchor
            || !review.current(now)
            || selection.snapshot.key != review.account
            || selection.generation != review.generation
            || selection.evidence == review.evidence
        {
            return Err(Error::Review);
        }
        let key = self.check_selection(now, selection)?;
        let stamp = Stamp::from_segment(segment).ok_or(Error::Review)?;
        let selected = segment.thread.binding().selection();
        if selected.account != selection.snapshot.key
            || selected.scope != selection.scope
            || stamp.policy != selection.policy
            || self.live_parks.get(&key) != Some(&review.child)
            || self.state.evidence.contains(review.evidence.as_str())
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &selection.evidence,
            Change::ReacquireParked {
                key: key.clone(),
                generation: selection.generation,
                previous_run: review.run.as_str().into(),
                run: selection.run.as_str().into(),
                claim: Claim {
                    stamp,
                    previous: Some(checkpoint),
                },
                child: review.child,
                review_evidence: Some(review.evidence.as_str().into()),
            },
        )?;
        self.live_parks.remove(&key);
        self.anchor()
    }

    /// Explicit recovery after actual exit. Works after restart, but only
    /// with independent cleanup and registry evidence; never a timer.
    pub fn release_parked(
        &mut self,
        now: u64,
        anchor: Anchor,
        review: &ParkExitReview,
    ) -> Result<Anchor, Error> {
        if self.anchor()? != anchor
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || !review.exit_verified
            || !review.effects_resolved
            || !review.registry_verified
            || !review.checkpoint_verified
            || !review.confirmed
        {
            return Err(Error::Review);
        }
        let key = Key::from(&review.account);
        self.append(
            now,
            &review.evidence,
            Change::ReleaseParked {
                key: key.clone(),
                generation: review.generation,
                run: review.run.as_str().into(),
                child: review.child,
            },
        )?;
        self.live_parks.remove(&key);
        self.anchor()
    }
    /// Preflight the exact live retained claim before staging a new run.
    /// Reopened journals cannot reattach to an old child.
    pub(crate) fn check_retained_admission(
        &self,
        store: &mut impl AnchorStore,
        retention: &Retention,
        generation: u64,
    ) -> Result<Anchor, Error> {
        let anchor = self.require_published(store)?;
        let key = Key::from(&retention.segment.thread.binding().selection().account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        let stamp = Stamp::from_segment(&retention.segment).ok_or(Error::Review)?;
        let saved = self
            .state
            .checkpoints
            .get(&(key.clone(), stamp.thread.clone()))
            .ok_or(Error::Stale)?;
        if p.status != Status::Parked
            || p.generation != generation
            || p.hold.as_deref() != Some(retention.previous.run.as_str())
            || self.live_parks.get(&key) != Some(&retention.child)
            || self.state.parked.get(&key) != Some(&retention.child)
            || self.state.scoped.contains_key(&key)
            || saved.stamp != stamp
            || saved.profile_generation != generation
            || saved.run != retention.previous.run.as_str()
            || saved.checkpoint != retention.checkpoint
            || saved.terminal_evidence != retention.terminal.as_str()
            || saved.checkpoint_evidence != retention.checkpoint_evidence.as_str()
            || retention.child.worker_epoch != retention.previous.worker.epoch
            || retention.child.worker_id != retention.previous.worker.id
        {
            return Err(Error::Stale);
        }
        Ok(anchor)
    }
    /// Fence a failed handoff while the old retained hold is still current.
    /// Never clear the hold or restore a dead child's session.
    pub(crate) fn commit_retained_failure(
        &mut self,
        store: &mut impl AnchorStore,
        retention: &Retention,
        generation: u64,
        now: u64,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        let previous = self.check_retained_admission(store, retention, generation)?;
        let account = &retention.segment.thread.binding().selection().account;
        self.fence(now, account, generation, evidence)?;
        self.publish_current(store, previous)
    }

    /// Host adapter for a supervisor-issued retention transition. The
    /// anchor store must be independent of the journal and monotonic.
    pub fn commit_retention(
        &mut self,
        now: u64,
        store: &mut impl AnchorStore,
        retention: &Retention,
        review: &ParkReview,
        book: &Book,
    ) -> Result<Anchor, Error> {
        if !retention.matches_review(review) {
            return Err(Error::Review);
        }
        let completed = book
            .completed_checkpoint(retention.segment.thread.id(), &retention.previous.run)
            .ok_or(Error::Review)?;
        if completed.segment != retention.segment
            || completed.pending.worker != retention.previous.worker
            || completed.native.checkpoint != retention.checkpoint
            || completed.terminal != retention.terminal
            || completed.evidence != retention.checkpoint_evidence
        {
            return Err(Error::Review);
        }
        let previous = store.current()?;
        let next =
            self.park_checkpointed(now, previous, review, book, retention.segment.thread.id())?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }

    /// Host adapter for the exact successor of a supervisor-issued retained
    /// session. Return a new anchor only after independent CAS and readback.
    /// If either fails, the new journal hold remains in place; no I/O may
    /// proceed until a trusted recovery resolves the uncertain publication.
    pub fn commit_reacquire(
        &mut self,
        now: u64,
        store: &mut impl AnchorStore,
        retention: &Retention,
        next_lease: &Lease,
        selection: &SelectionReview,
        review: &ParkReview,
    ) -> Result<Anchor, Error> {
        if !retention.matches_review(review)
            || !retention.matches_successor(next_lease)
            || selection.run != next_lease.run
            || now >= next_lease.deadline_ms
            || selection.expires_ms > next_lease.deadline_ms
            || review.expires_ms > next_lease.deadline_ms
        {
            return Err(Error::Review);
        }
        let previous = store.current()?;
        let next = self.reacquire_parked(
            now,
            previous,
            selection,
            review,
            &retention.segment,
            retention.checkpoint,
        )?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }

    /// Close the exact retained hold after independent exit verification.
    pub fn commit_parked_exit(
        &mut self,
        now: u64,
        store: &mut impl AnchorStore,
        review: &ParkExitReview,
    ) -> Result<Anchor, Error> {
        let previous = store.current()?;
        let next = self.release_parked(now, previous, review)?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }

    /// Close an active checkpoint after independent exit verification.
    pub fn commit_release(
        &mut self,
        now: u64,
        store: &mut impl AnchorStore,
        review: &ReleaseReview,
        book: &Book,
        thread: &ThreadId,
    ) -> Result<Anchor, Error> {
        let previous = store.current()?;
        let next = self.release_checkpointed(now, previous, review, book, thread)?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }

    /// Caller stores this head in an independently protected monotonic
    /// registry. It is not a signature or proof against same-file rollback.
    pub fn anchor(&self) -> Result<Anchor, Error> {
        self.healthy()?;
        Ok(Anchor {
            sequence: self.state.sequence,
            tail: self.tail,
        })
    }
    /// Inspect a ready checkpoint for the exact account/thread and trusted
    /// external anchor. Revoked, uncertain or held profiles expose no resume metadata.
    pub fn checkpoint_view(
        &self,
        anchor: Anchor,
        account: &AccountKey,
        thread: &ThreadId,
    ) -> Result<Option<CheckpointView>, Error> {
        if self.anchor()? != anchor {
            return Err(Error::Stale);
        }
        let key = Key::from(account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if p.status != Status::Ready || p.hold.is_some() || self.state.scoped.contains_key(&key) {
            return Err(Error::State);
        }
        let Some(saved) = self.state.checkpoints.get(&(key, thread.as_str().into())) else {
            return Ok(None);
        };
        if saved.profile_generation != p.generation
            || saved.profile != p.profile
            || Some(saved.identity) != p.identity
            || saved.release != p.release
        {
            return Err(Error::Stale);
        }
        Ok(Some(saved.view().ok_or(Error::Integrity)?))
    }
    /// Rebuild only logical Book metadata with a fresh binding. A successful
    /// restore never starts/resumes a child or grants permission.
    pub fn restore_checkpoint(
        &self,
        now: u64,
        review: &RestoreReview,
        segment: Segment,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        pool: &mut Pool,
        book: &mut Book,
    ) -> Result<(), Error> {
        self.healthy()?;
        let stamp = Stamp::from_segment(&segment).ok_or(Error::Review)?;
        let key = Key::from(&segment.thread.binding().selection().account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        let saved = self
            .state
            .checkpoints
            .get(&(key.clone(), stamp.thread.clone()))
            .ok_or(Error::State)?;
        if self.state.switches.contains_key(&stamp.thread)
            || self.anchor()? != review.anchor
            || now < self.state.now
            || now < review.observed_ms
            || now >= review.expires_ms
            || review.expires_ms - review.observed_ms > MAX_TTL_MS
            || !review.confirmed
            || !review.ownership_verified
            || !review.history_verified
            || !review.no_unresolved_effects
            || !review.no_live_workers
            || !review.registry_verified
            || !review.current_segment_verified
            || !review.local_session_live
            || !review.read_only_profile_verified
            || p.status != Status::Ready
            || p.hold.is_some()
            || self.state.scoped.contains_key(&key)
            || p.generation != review.generation
            || saved.profile_generation != review.generation
            || saved.profile != review.profile
            || saved.identity != review.identity
            || saved.release != review.release
            || p.profile != saved.profile
            || p.identity != Some(saved.identity)
            || p.release != saved.release
            || saved.stamp != stamp
            || saved.run != review.last_run.as_str()
            || saved.checkpoint != review.checkpoint
            || self.state.evidence.contains(review.evidence.as_str())
        {
            return Err(Error::Review);
        }
        segment
            .thread
            .binding()
            .revalidate(account, negotiated, now)
            .map_err(|_| Error::Stale)?;
        let mapping = saved.mapping().ok_or(Error::Integrity)?;
        book.restore_checkpoint(pool, now, segment, mapping, review.evidence.clone())
            .map_err(|_| Error::Review)
    }
    /// Latch revocation before stopping the worker. Generation changes
    /// immediately and outstanding holds survive until reconciliation.
    /// Compare the independently stored head before every mutation or
    /// physical effect. A mismatch must never be repaired by overwriting it.
    pub fn require_published(&self, store: &mut impl AnchorStore) -> Result<Anchor, Error> {
        let previous = store.current()?;
        if self.anchor()? != previous {
            return Err(Error::Uncertain);
        }
        Ok(previous)
    }
    /// Inspect a single unpublished restrictive record after reopening.
    /// No mutation, truncation, skipped record or rollback is authorized.
    /// Never publish a record which makes credentials or a checkpoint ready.
    pub fn anchor_recovery_plan(
        &self,
        store: &mut impl AnchorStore,
    ) -> Result<AnchorRecoveryPlan, Error> {
        self.healthy()?;
        if self.recovery_path.is_none() || !self.live_parks.is_empty() {
            return Err(Error::Review);
        }
        let last = self.last.as_ref().ok_or(Error::State)?;
        let previous = store.current()?;
        let next = self.anchor()?;
        if previous.sequence.checked_add(1) != Some(next.sequence)
            || last.sequence != next.sequence
            || last.previous != previous.tail
        {
            return Err(Error::Uncertain);
        }
        let (key, operation) = match &last.change {
            Change::AcquireScoped { key, .. } => (key, AnchorRecoveryOperation::ScopedAcquire),
            Change::Fence { key, .. } => (key, AnchorRecoveryOperation::Fence),
            Change::Revoke { key, .. } => (key, AnchorRecoveryOperation::Revoke),
            Change::RecoverScoped { key, .. } => (key, AnchorRecoveryOperation::ScopedRecovery),
            _ => return Err(Error::Review),
        };
        let p = self.state.profiles.get(key).ok_or(Error::Integrity)?;
        if key.provider != "codex"
            || !matches!(
                p.status,
                Status::InUse | Status::Uncertain | Status::Revoked
            )
            || (operation == AnchorRecoveryOperation::ScopedAcquire
                && (p.hold.is_none() || !self.state.scoped.contains_key(key)))
        {
            return Err(Error::Review);
        }
        let account = AccountKey {
            owner: OwnerId::parse(&key.owner).map_err(|_| Error::Integrity)?,
            provider: crate::ProviderId::parse(&key.provider).map_err(|_| Error::Integrity)?,
            account: AccountId::parse(&key.account).map_err(|_| Error::Integrity)?,
        };
        Ok(AnchorRecoveryPlan {
            journal: self.journal_id,
            previous,
            next,
            account,
            operation,
            generation: p.generation,
            profile: p.profile,
            status: p.status,
            held: p.hold.is_some(),
            hold: p.hold.clone(),
            record_evidence: EvidenceId::parse(&last.evidence).map_err(|_| Error::Integrity)?,
        })
    }

    /// One-step roll-forward only, after reopening both exclusive handles
    /// with an independently reviewed floor. The principal must prevent all
    /// provider effects during recovery; no worker/lease is reconstructed.
    /// The recovery authorization is durably recorded by the independent
    /// authority before the CAS, not by adding another unpublished record.
    pub fn recover_anchor(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &AnchorRecoveryReview,
        authority: &mut impl AnchorRecoveryAuthority,
    ) -> Result<Anchor, Error> {
        let plan = self.anchor_recovery_plan(store)?;
        if plan != review.plan
            || review.floor != plan.previous
            || now < self.state.now
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
        {
            return Err(Error::Review);
        }
        let ids = [
            &review.authorization,
            &review.floor_evidence,
            &review.quiescence,
            &review.registry,
            &review.storage,
        ];
        if ids.iter().enumerate().any(|(i, id)| {
            !valid_id(id.as_str())
                || self.state.evidence.contains(id.as_str())
                || ids[..i].contains(id)
        }) {
            return Err(Error::Review);
        }
        let path = self.recovery_path.as_ref().ok_or(Error::Review)?;
        verify_path(path)?;
        authority.review_and_record(path, &self.file, review, now)?;
        // Re-read the locked journal after the external review. A matching
        // sequence alone cannot prove ancestry or a stable file handle.
        self.poisoned = true;
        self.file.sync_all().map_err(|_| Error::Uncertain)?;
        let (state, tail, length, last) = replay_journal(&mut self.file, self.journal_id)?;
        verify_path(path).map_err(|_| Error::Uncertain)?;
        if state.sequence != plan.next.sequence
            || tail != plan.next.tail
            || length != self.length
            || last.as_ref().map(|e| e.previous) != Some(plan.previous.tail)
            || store.current()? != plan.previous
        {
            return Err(Error::Uncertain);
        }
        #[cfg(target_os = "linux")]
        if let Some((bound, uid)) = &self.private_binding {
            self.verify_private_handle(bound, *uid).map_err(|_| Error::Uncertain)?;
        }
        publish_anchor(store, plan.previous, plan.next)?;
        self.recovery_path = None;
        self.last = None;
        self.poisoned = false;
        Ok(plan.next)
    }

    fn publish_current(
        &self,
        store: &mut impl AnchorStore,
        previous: Anchor,
    ) -> Result<Anchor, Error> {
        let next = self.anchor()?;
        publish_anchor(store, previous, next)?;
        Ok(next)
    }
    /// Called only with an exact quarantined worker view from the supervisor.
    /// An expired retained or active run keeps its hold. A stale event
    /// cannot fence a different run, account or parked child.
    pub(crate) fn commit_worker_fence(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        worker: &crate::lifecycle::View,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        if worker.surface != crate::lifecycle::Surface::CodexAppServer
            || worker.phase != crate::lifecycle::Phase::Quarantined
        {
            return Err(Error::Review);
        }
        let account = &worker.thread.binding().selection().account;
        let key = Key::from(account);
        let slot = self.state.profiles.get(&key).ok_or(Error::State)?;
        if slot.hold.as_deref() != Some(worker.last_run.as_str()) {
            return Err(Error::Stale);
        }
        match slot.status {
            Status::Revoked | Status::Uncertain => return Ok(previous),
            Status::InUse => {
                let claim = self.state.scoped.get(&key).ok_or(Error::Review)?;
                if claim.stamp.thread != worker.thread.id().as_str() {
                    return Err(Error::Stale);
                }
                if self.state.retained_active.get(&key).is_some_and(|c| {
                    c.worker_epoch != worker.worker.epoch || c.worker_id != worker.worker.id
                }) {
                    return Err(Error::Stale);
                }
            }
            Status::Parked => {
                let c = self.state.parked.get(&key).ok_or(Error::State)?;
                let saved = self
                    .state
                    .checkpoints
                    .get(&(key.clone(), worker.thread.id().as_str().into()))
                    .ok_or(Error::Stale)?;
                if c.worker_epoch != worker.worker.epoch
                    || c.worker_id != worker.worker.id
                    || saved.run != worker.last_run.as_str()
                {
                    return Err(Error::Stale);
                }
            }
            _ => return Err(Error::State),
        }
        let generation = slot.generation;
        self.append(now, evidence, Change::Fence { key, generation })?;
        self.publish_current(store, previous)
    }

    pub fn commit_revoke(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        account: &AccountKey,
        generation: u64,
        confirmed: bool,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.revoke(now, account, generation, confirmed, evidence)?;
        self.publish_current(store, previous)
    }
    /// Recover an exact failed scoped admission without replay. The host
    /// supplies independent physical, effects, registry and history reviews.
    /// A failed append/CAS leaves live Pool/Book unchanged and blocks
    /// subsequent composed operations until protected-anchor reconciliation.
    pub fn recover_scoped(
        &mut self,
        store: &mut impl AnchorStore,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        review: &ScopedRecoveryReview,
        authority: &mut impl ScopedRecoveryAuthority,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        let account = &review.segment.thread.binding().selection().account;
        let scope = &review.segment.thread.binding().selection().scope;
        let thread = review.segment.thread.id();
        let key = Key::from(account);
        let stamp = Stamp::from_segment(&review.segment).ok_or(Error::Review)?;
        let slot = self.state.profiles.get(&key).ok_or(Error::State)?;
        let claim = self.state.scoped.get(&key).ok_or(Error::State)?;
        if review.anchor != previous
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || slot.generation != review.generation
            || slot.profile != review.profile
            || slot.identity != Some(review.identity)
            || slot.release != review.release
            || slot.hold.as_deref() != Some(review.run.as_str())
            || !matches!(
                slot.status,
                Status::InUse | Status::Uncertain | Status::Revoked
            )
            || claim.stamp != stamp
            || !nonzero(review.history)
            || !nonzero(review.workspace)
            || self.state.parked.contains_key(&key)
        {
            return Err(Error::Review);
        }
        let mut next_pool = pool.stage();
        let mut next_book = book.stage();
        next_pool.advance(now).map_err(|_| Error::Review)?;
        let relevant = |t: &crate::ThreadBinding| {
            let s = t.binding().selection();
            &s.account == account || &s.scope == scope
        };
        // At most the exact never-launched worker can remain live. A
        // claimed launch (even one that returned an error) needs real reap.
        for view in next_pool
            .views()
            .into_iter()
            .filter(|v| relevant(&v.thread))
        {
            if Some(view.worker) != review.worker
                || view.thread != review.segment.thread
                || view.last_run != review.run
            {
                return Err(Error::Busy);
            }
            next_pool
                .abandon_unlaunched(
                    now,
                    view.worker,
                    &review.segment.thread,
                    &review.run,
                    review.physical.clone(),
                )
                .map_err(|_| Error::Busy)?;
        }
        let retired: Vec<_> = next_pool
            .retired()
            .filter(|r| relevant(&r.thread) && r.reconciliation.is_none())
            .cloned()
            .collect();
        for r in retired {
            if Some(r.worker) != review.worker
                || r.thread != review.segment.thread
                || r.run != review.run
            {
                return Err(Error::Busy);
            }
            next_pool
                .reconcile(
                    crate::lifecycle::Reconcile {
                        worker: r.worker,
                        run: review.run.clone(),
                        evidence: review.effects.clone(),
                        effects_resolved: true,
                    },
                    true,
                )
                .map_err(|_| Error::Review)?;
        }
        match next_book.pending_run(thread).cloned() {
            Some(pending) => {
                if Some(pending.worker) != review.worker
                    || pending.run != review.run
                    || pending.segment != review.segment
                    || !next_pool.retired().any(|r| {
                        r.worker == pending.worker
                            && r.thread == review.segment.thread
                            && r.run == review.run
                            && r.reconciliation.is_some()
                    })
                {
                    return Err(Error::Review);
                }
                next_book
                    .recover(
                        &mut next_pool,
                        now,
                        crate::lifecycle::sessions::Recovery {
                            pending,
                            history: review.history,
                            workspace_revision: review.workspace,
                            evidence: review.history_review.clone(),
                            confirmed: true,
                            authoritative_history_verified: true,
                        },
                    )
                    .map_err(|_| Error::Review)?;
            }
            // Only a genuinely absent logical session can take the restart
            // route. Do not silently drop a checkpoint or a different chat.
            None if review.worker.is_none() && next_book.view(scope).is_none() => {}
            None => return Err(Error::Review),
        }
        next_pool.revoke(now, account).map_err(|_| Error::Review)?;
        // A trusted authority must bind all observations to this exact
        // reservation and attest that central admission is disabled.
        authority.revalidate(review, now)?;
        if self.require_published(store)? != previous {
            return Err(Error::Stale);
        }
        self.append(
            now,
            &review.evidence,
            Change::RecoverScoped {
                key: key.clone(),
                generation: review.generation,
                run: review.run.as_str().into(),
                stamp,
                physical: review.physical.as_str().into(),
                effects: review.effects.as_str().into(),
                registry: review.registry.as_str().into(),
                history_review: review.history_review.as_str().into(),
                history: review.history,
                workspace: review.workspace,
            },
        )?;
        self.live_parks.remove(&key);
        let anchor = self.publish_current(store, previous)?;
        *pool = next_pool;
        *book = next_book;
        Ok(anchor)
    }

    pub fn commit_reconcile(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &ReconcileReview,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.reconcile(now, review)?;
        self.publish_current(store, previous)
    }
    pub(crate) fn commit_begin_logout(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &crate::codex::wire_v2::logout::Review,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.begin_logout(now, review)?;
        self.publish_current(store, previous)
    }
    pub(crate) fn commit_finish_logout(
        &mut self,
        store: &mut impl AnchorStore,
        now: u64,
        review: &crate::codex::wire_v2::logout::Review,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        let previous = self.require_published(store)?;
        self.finish_logout(now, review, evidence)?;
        self.publish_current(store, previous)
    }
    pub fn revoke(
        &mut self,
        now: u64,
        account: &AccountKey,
        generation: u64,
        confirmed: bool,
        evidence: &EvidenceId,
    ) -> Result<(), Error> {
        if !confirmed {
            return Err(Error::Review);
        }
        let key = Key::from(account);
        self.append(
            now,
            evidence,
            Change::Revoke {
                key: key.clone(),
                generation,
            },
        )?;
        self.live_parks.remove(&key);
        Ok(())
    }
    pub fn fence(
        &mut self,
        now: u64,
        account: &AccountKey,
        generation: u64,
        evidence: &EvidenceId,
    ) -> Result<(), Error> {
        let key = Key::from(account);
        self.append(
            now,
            evidence,
            Change::Fence {
                key: key.clone(),
                generation,
            },
        )?;
        self.live_parks.remove(&key);
        Ok(())
    }
    /// Durable, exclusive physical logout claim. Revocation and cleanup
    /// of prior workers must already have been committed; never run logout
    /// concurrently with inference or onboarding.
    pub(crate) fn begin_logout(
        &mut self,
        now: u64,
        review: &crate::codex::wire_v2::logout::Review,
    ) -> Result<(), Error> {
        self.healthy()?;
        let key = Key::from(&review.account);
        let p = self.state.profiles.get(&key).ok_or(Error::State)?;
        if !review.valid_at(now)
            || p.profile != review.profile
            || p.identity != Some(review.identity)
            || p.release != review.release
            || p.schema != review.schema
            || p.policy != review.policy
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::BeginLogout {
                key,
                generation: review.generation,
            },
        )
    }
    pub(crate) fn check_logout(
        &self,
        now: u64,
        review: &crate::codex::wire_v2::logout::Review,
    ) -> Result<(), Error> {
        self.healthy()?;
        let p = self
            .state
            .profiles
            .get(&Key::from(&review.account))
            .ok_or(Error::State)?;
        if now < self.state.now
            || !review.valid_at(now)
            || p.generation != review.generation
            || p.status != Status::LoggingOut
            || p.hold.as_deref() != Some(review.evidence.as_str())
            || p.profile != review.profile
            || p.identity != Some(review.identity)
            || p.release != review.release
            || p.schema != review.schema
            || p.policy != review.policy
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Only the dedicated physical supervisor calls this after verified
    /// native readback, direct reaping and independent exit/credential evidence.
    pub(crate) fn finish_logout(
        &mut self,
        now: u64,
        review: &crate::codex::wire_v2::logout::Review,
        evidence: &EvidenceId,
    ) -> Result<(), Error> {
        self.check_logout(now, review)?;
        self.append(
            now,
            evidence,
            Change::FinishLogout {
                key: Key::from(&review.account),
                generation: review.generation,
                claim: review.evidence.as_str().into(),
            },
        )
    }

    /// Cleanup evidence is not a native logout implementation. The host
    /// must verify actual logout and all resources before setting logged_out.
    pub fn reconcile(&mut self, now: u64, review: &ReconcileReview) -> Result<(), Error> {
        if !review.confirmed
            || !review.exit_verified
            || !review.effects_resolved
            || !review.registry_revocation_verified
        {
            return Err(Error::Review);
        }
        self.append(
            now,
            &review.evidence,
            Change::Reconcile {
                key: Key::from(&review.account),
                generation: review.generation,
                logged_out: review.logout_verified,
            },
        )
    }
}
/// Trusted host review, not IPC input or a provider assertion.
/// Independent protected anchor storage. Implementations must compare and
/// swap the exact old head and persist the new head before returning.
/// This contract is not itself a vault or a durable storage implementation.
pub trait AnchorStore {
    fn current(&mut self) -> Result<Anchor, Error>;
    fn compare_and_swap(&mut self, previous: Anchor, next: Anchor) -> Result<(), Error>;
}
pub(crate) fn publish_anchor(
    store: &mut impl AnchorStore,
    previous: Anchor,
    next: Anchor,
) -> Result<(), Error> {
    if previous.sequence.checked_add(1) != Some(next.sequence) || previous.tail == next.tail {
        return Err(Error::Integrity);
    }
    store
        .compare_and_swap(previous, next)
        .map_err(|_| Error::Uncertain)?;
    if store.current().map_err(|_| Error::Uncertain)? != next {
        return Err(Error::Uncertain);
    }
    Ok(())
}

/// Allowlisted journal operations which cannot make a profile Ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorRecoveryOperation {
    ScopedAcquire,
    Fence,
    Revoke,
    ScopedRecovery,
}

/// Metadata only, for the principal's independent recovery review.
#[derive(Clone, PartialEq, Eq)]
pub struct AnchorRecoveryPlan {
    pub journal: Digest,
    pub previous: Anchor,
    pub next: Anchor,
    pub account: AccountKey,
    pub operation: AnchorRecoveryOperation,
    pub generation: u64,
    pub profile: Digest,
    pub status: Status,
    pub held: bool,
    pub hold: Option<String>,
    pub record_evidence: EvidenceId,
}
pub struct AnchorRecoveryReview {
    pub plan: AnchorRecoveryPlan,
    pub floor: Anchor,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub authorization: EvidenceId,
    pub floor_evidence: EvidenceId,
    pub quiescence: EvidenceId,
    pub registry: EvidenceId,
    pub storage: EvidenceId,
}
pub trait AnchorRecoveryAuthority {
    /// Verify the actual protected journal handle/path, independent monotonic
    /// floor, exact journal record and registry state, and global quiescence
    /// (old epoch retired, no outstanding effects or workers, all admissions
    /// disabled during recovery). Persist the exact authorization and its
    /// independent evidence IDs before returning. Reject replays; never
    /// implement this with a caller-provided bool or the journal itself.
    fn review_and_record(
        &mut self,
        journal_path: &Path,
        journal_file: &File,
        review: &AnchorRecoveryReview,
        now: u64,
    ) -> Result<(), Error>;
}

/// A principal-owned binding for a single scoped journal claim. The
/// trusted anchor must be obtained independently; a matching local file is
/// not proof that the registry, broker or native identity is still current.
/// No credential bytes or provider wire identifiers are stored.
pub struct ActiveScope {
    anchor: Anchor,
    generation: u64,
    segment: Segment,
    lease: Lease,
    connection: ConnectionId,
}
impl ActiveScope {
    pub fn new(
        journal: &Journal,
        anchor: Anchor,
        generation: u64,
        segment: Segment,
        lease: Lease,
        connection: ConnectionId,
        now: u64,
    ) -> Result<Self, Error> {
        let scope = Self {
            anchor,
            generation,
            segment,
            lease,
            connection,
        };
        scope.check_claim(journal)?;
        if now < journal.state.now || now >= scope.lease.deadline_ms {
            return Err(Error::Review);
        }
        Ok(scope)
    }

    fn check_claim(&self, journal: &Journal) -> Result<(), Error> {
        if journal.anchor()? != self.anchor {
            return Err(Error::Stale);
        }
        let account = &self.segment.thread.binding().selection().account;
        journal.check_run(account, self.generation, &self.lease.run)?;
        let key = Key::from(account);
        let claim = journal.state.scoped.get(&key).ok_or(Error::Review)?;
        if journal
            .state
            .retained_active
            .get(&key)
            .is_some_and(|child| {
                *child != ParkIdentity::from_connection(self.lease.worker, &self.connection)
            })
        {
            return Err(Error::Review);
        }
        if Stamp::from_segment(&self.segment).as_ref() != Some(&claim.stamp) {
            return Err(Error::Review);
        }
        Ok(())
    }

    /// Check every operation against both the scoped hold and a fresh,
    /// independently authenticated registry/broker observation. The callback
    /// must revalidate the exact dispatch, account, credential generation,
    /// scope, request, policy, entitlement and zero additional cost.
    /// No positive result is cached or extended by this adapter.
    pub fn check(
        &self,
        journal: &Journal,
        trusted_anchor: Anchor,
        review: &ActiveReview<'_>,
        broker_review: impl FnOnce(&ActiveReview<'_>, u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if trusted_anchor != self.anchor
            || review.lease != &self.lease
            || review.connection != &self.connection
            || review.thread != &self.segment.thread
            || review.policy != self.segment.policy_revision
        {
            return Err(Error::Review);
        }
        self.check_claim(journal)?;
        journal.check_active_auth(self.generation, review)?;
        broker_review(review, self.generation)
    }

    /// Fence only this exact held run, even after its lease expires.
    /// This does not revoke the central account, prove process exit or
    /// authorize another run. Return the new anchor for protected storage;
    /// registry persistence and broker interruption are external obligations.
    pub fn fence(
        self,
        journal: &mut Journal,
        trusted_anchor: Anchor,
        now: u64,
        evidence: &EvidenceId,
    ) -> Result<Anchor, Error> {
        if trusted_anchor != self.anchor {
            return Err(Error::Stale);
        }
        self.check_claim(journal)?;
        let account = &self.segment.thread.binding().selection().account;
        journal.fence_run(now, account, self.generation, &self.lease.run, evidence)?;
        journal.anchor()
    }
}

/// Independent review of the still-live retained child and its idle state.
pub struct ParkReview {
    pub account: AccountKey,
    pub generation: u64,
    pub run: RunId,
    pub child: ParkIdentity,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub idle_verified: bool,
    pub exclusive_child_verified: bool,
    pub effects_resolved: bool,
    pub checkpoint_verified: bool,
    pub registry_verified: bool,
}
impl ParkReview {
    fn current(&self, now: u64) -> bool {
        self.child.valid()
            && self.observed_ms <= now
            && now < self.expires_ms
            && self.expires_ms.saturating_sub(self.observed_ms) <= MAX_TTL_MS
            && self.idle_verified
            && self.exclusive_child_verified
            && self.effects_resolved
            && self.checkpoint_verified
            && self.registry_verified
    }
}
pub struct ParkExitReview {
    pub account: AccountKey,
    pub generation: u64,
    pub run: RunId,
    pub child: ParkIdentity,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub exit_verified: bool,
    pub effects_resolved: bool,
    pub registry_verified: bool,
    pub checkpoint_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSummary {
    pub account: AccountId,
    pub generation: u64,
    pub status: Status,
    pub held: bool,
}
/// Fresh central readback of the exact staged registration, not a grant.
pub struct ActivationReview {
    pub account: AccountKey,
    pub generation: u64,
    pub claim: EvidenceId,
    pub staged: EvidenceId,
    pub anchor: Anchor,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub registry_verified: bool,
    pub native_profile_verified: bool,
    pub no_live_workers: bool,
}
pub struct RemovalReview {
    pub account: AccountKey,
    pub generation: u64,
    pub anchor: Anchor,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub registry_removed: bool,
    pub credentials_removed: bool,
    pub profile_cleanup_verified: bool,
    pub no_live_workers: bool,
    pub effects_resolved: bool,
}
/// Explicit user-authorized no-transfer Codex account switch. The target
/// selection review is metadata only; its run ID is not reserved or used.
pub struct ManualSwitchReview {
    pub handoff: Handoff,
    pub target: SelectionReview,
    pub source_generation: u64,
    pub observed_ms: u64,
    pub source_history_verified: bool,
    pub empty_target_verified: bool,
    pub no_live_workers: bool,
}
pub struct SelectionReview {
    pub snapshot: AccountSnapshot,
    pub scope: Scope,
    pub generation: u64,
    pub profile: Digest,
    pub identity: Digest,
    pub release: Digest,
    pub policy: Digest,
    pub run: RunId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub confirmed: bool,
    pub registry_verified: bool,
    pub official_route_verified: bool,
    pub zero_additional_api_cost: bool,
}
pub struct ReleaseReview {
    pub account: AccountKey,
    pub generation: u64,
    pub run: RunId,
    pub evidence: EvidenceId,
    pub exit_verified: bool,
    pub effects_resolved: bool,
    pub checkpoint_verified: bool,
}
/// Principal-only observations for a failed scoped reservation. No RPC,
/// new credential, native mapping or permission is recovered by this action.
pub struct ScopedRecoveryReview {
    pub anchor: Anchor,
    pub segment: Segment,
    pub run: RunId,
    pub generation: u64,
    pub profile: Digest,
    pub identity: Digest,
    pub release: Digest,
    pub worker: Option<crate::lifecycle::WorkerId>,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub physical: EvidenceId,
    pub effects: EvidenceId,
    pub registry: EvidenceId,
    pub history_review: EvidenceId,
    pub history: Digest,
    pub workspace: Digest,
}
pub trait ScopedRecoveryAuthority {
    /// Verify the actual absence of all owned processes, released handles
    /// and drained callbacks, resolved effects, disabled central admission
    /// and authoritative history for this exact anchor/account/run/scope.
    /// No default implementation and no trust in caller-supplied flags.
    fn revalidate(&mut self, review: &ScopedRecoveryReview, now: u64) -> Result<(), Error>;
}

pub struct ReconcileReview {
    pub account: AccountKey,
    pub generation: u64,
    pub evidence: EvidenceId,
    pub confirmed: bool,
    pub exit_verified: bool,
    pub effects_resolved: bool,
    pub registry_revocation_verified: bool,
    pub logout_verified: bool,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, ProviderId};
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn key(s: &str) -> AccountKey {
        AccountKey {
            owner: OwnerId::parse("owner").unwrap(),
            provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse(s).unwrap(),
        }
    }
    fn enroll(k: &AccountKey, profile: Digest) -> Change {
        Change::Enroll {
            key: Key::from(k),
            profile,
            release: [2; 32],
            schema: [3; 32],
            policy: [4; 32],
            fingerprint: [5; 32],
            expected_identity: Some([6; 32]),
        }
    }
    fn registered(j: &mut Journal, k: &AccountKey) {
        j.append(1, &ev("claim"), enroll(k, [1; 32])).unwrap();
        j.append(
            2,
            &ev("registry"),
            Change::Register {
                key: Key::from(k),
                generation: 1,
                claim: "claim".into(),
                fingerprint: [5; 32],
                identity: [6; 32],
                identity_evidence: "identity".into(),
                exit_evidence: "exit".into(),
            },
        )
        .unwrap();
    }
    #[test]
    fn registration_identity_is_reserved_until_removal_and_scoped_to_owner() {
        let d = tempfile::tempdir().unwrap();
        let mut j = Journal::create(&d.path().join("profiles.log"), [9; 32]).unwrap();
        let a = key("a");
        let b = key("b");
        registered(&mut j, &a);
        assert!(j.review_registration_identity(&a, [6; 32]).is_ok());
        assert_eq!(j.review_registration_identity(&b, [6; 32]), Err(Error::Busy));
        assert!(j.review_registration_identity(&b, [7; 32]).is_ok());
        assert_eq!(j.review_registration_identity(&b, [0; 32]), Err(Error::Review));
        let other_owner = AccountKey {
            owner: OwnerId::parse("other").unwrap(),
            ..b.clone()
        };
        assert!(j.review_registration_identity(&other_owner, [6; 32]).is_ok());

        // Test the policy for unresolved and retired metadata without
        // manufacturing a physical logout or removal receipt.
        let slot = j.state.profiles.get_mut(&Key::from(&a)).unwrap();
        slot.status = Status::Uncertain;
        assert_eq!(j.review_registration_identity(&b, [6; 32]), Err(Error::Busy));
        j.state.profiles.get_mut(&Key::from(&a)).unwrap().status = Status::Removed;
        assert!(j.review_registration_identity(&b, [6; 32]).is_ok());
    }
    struct RecoveryStore {
        head: Anchor,
        fail: bool,
    }
    impl AnchorStore for RecoveryStore {
        fn current(&mut self) -> Result<Anchor, Error> {
            Ok(self.head)
        }
        fn compare_and_swap(&mut self, previous: Anchor, next: Anchor) -> Result<(), Error> {
            if self.fail || previous != self.head {
                return Err(Error::Stale);
            }
            self.head = next;
            Ok(())
        }
    }
    struct RecoveryPrincipal {
        allow: bool,
        calls: usize,
    }
    impl AnchorRecoveryAuthority for RecoveryPrincipal {
        fn review_and_record(
            &mut self,
            _: &Path,
            _: &File,
            _: &AnchorRecoveryReview,
            _: u64,
        ) -> Result<(), Error> {
            self.calls += 1;
            if self.allow {
                Ok(())
            } else {
                Err(Error::Review)
            }
        }
    }
    fn anchor_review(plan: AnchorRecoveryPlan) -> AnchorRecoveryReview {
        AnchorRecoveryReview {
            floor: plan.previous,
            plan,
            observed_ms: 4,
            expires_ms: 20,
            authorization: ev("authorize"),
            floor_evidence: ev("floor"),
            quiescence: ev("quiescence"),
            registry: ev("registry-review"),
            storage: ev("storage"),
        }
    }
    #[test]
    fn anchor_recovery_requires_reopen_and_independent_authorization() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("journal");
        let account = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &account);
        let mut store = RecoveryStore {
            head: j.anchor().unwrap(),
            fail: false,
        };
        j.append(
            3,
            &ev("acquire"),
            Change::AcquireScoped {
                key: Key::from(&account),
                generation: 1,
                run: "run".into(),
                claim: Claim {
                    stamp: stamp(),
                    previous: None,
                },
            },
        )
        .unwrap();
        let expected = j.anchor().unwrap();
        assert!(j.anchor_recovery_plan(&mut store).is_err());
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert!(j.require_published(&mut store).is_err());
        let plan = j.anchor_recovery_plan(&mut store).unwrap();
        assert_eq!(plan.operation, AnchorRecoveryOperation::ScopedAcquire);
        assert_eq!(plan.next, expected);
        assert!(plan.held);
        let mut review = anchor_review(plan);
        let mut authority = RecoveryPrincipal {
            allow: false,
            calls: 0,
        };
        let original = store.head;
        review.floor = expected;
        assert_eq!(
            j.recover_anchor(&mut store, 4, &review, &mut authority),
            Err(Error::Review)
        );
        assert_eq!(authority.calls, 0);
        review.floor = original;
        review.storage = review.quiescence.clone();
        assert_eq!(
            j.recover_anchor(&mut store, 4, &review, &mut authority),
            Err(Error::Review)
        );
        assert_eq!(authority.calls, 0);
        review.storage = ev("storage");
        assert_eq!(
            j.recover_anchor(&mut store, 20, &review, &mut authority),
            Err(Error::Review)
        );
        assert_eq!(authority.calls, 0);
        assert_eq!(
            j.recover_anchor(&mut store, 4, &review, &mut authority),
            Err(Error::Review)
        );
        assert_eq!(store.head, original);
        authority.allow = true;
        let before = fs::read(&path).unwrap();
        assert_eq!(
            j.recover_anchor(&mut store, 4, &review, &mut authority),
            Ok(expected)
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(j.require_published(&mut store), Ok(expected));
        assert!(j.view(&account).unwrap().unwrap().held);
        assert!(
            j.recover_anchor(&mut store, 4, &review, &mut authority)
                .is_err()
        );
        assert_eq!(authority.calls, 2);
    }
    #[test]
    fn anchor_recovery_rejects_gaps_forks_and_ready_transitions() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("journal");
        let account = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        let genesis = j.anchor().unwrap();
        registered(&mut j, &account);
        let ready = j.anchor().unwrap();
        j.revoke(3, &account, 1, true, &ev("revoke")).unwrap();
        drop(j);
        let j = Journal::open(&path, [9; 32]).unwrap();
        let mut store = RecoveryStore {
            head: genesis,
            fail: false,
        };
        assert!(j.anchor_recovery_plan(&mut store).is_err());
        store.head = Anchor {
            sequence: ready.sequence,
            tail: [99; 32],
        };
        assert!(j.anchor_recovery_plan(&mut store).is_err());
        store.head = ready;
        assert_eq!(
            j.anchor_recovery_plan(&mut store).unwrap().operation,
            AnchorRecoveryOperation::Revoke
        );
        drop(j);
        let path = d.path().join("ready");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.append(1, &ev("claim"), enroll(&account, [1; 32]))
            .unwrap();
        let previous = j.anchor().unwrap();
        j.append(
            2,
            &ev("registry"),
            Change::Register {
                key: Key::from(&account),
                generation: 1,
                claim: "claim".into(),
                fingerprint: [5; 32],
                identity: [6; 32],
                identity_evidence: "identity".into(),
                exit_evidence: "exit".into(),
            },
        )
        .unwrap();
        drop(j);
        let j = Journal::open(&path, [9; 32]).unwrap();
        store.head = previous;
        assert!(matches!(
            j.anchor_recovery_plan(&mut store),
            Err(Error::Review)
        ));
    }
    #[test]
    fn failed_anchor_recovery_requires_new_locked_instance() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("journal");
        let account = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &account);
        let mut store = RecoveryStore {
            head: j.anchor().unwrap(),
            fail: true,
        };
        j.revoke(3, &account, 1, true, &ev("revoke")).unwrap();
        let next = j.anchor().unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        let review = anchor_review(j.anchor_recovery_plan(&mut store).unwrap());
        let mut authority = RecoveryPrincipal {
            allow: true,
            calls: 0,
        };
        assert_eq!(
            j.recover_anchor(&mut store, 4, &review, &mut authority),
            Err(Error::Uncertain)
        );
        assert_eq!(j.anchor(), Err(Error::Uncertain));
        store.fail = false;
        assert!(
            j.recover_anchor(&mut store, 4, &review, &mut authority)
                .is_err()
        );
        drop(j);
        // Simulate CAS success despite an ambiguous response: a fresh exact
        // readback needs no second publication or recovery authorization.
        store.head = next;
        let j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.require_published(&mut store), Ok(next));
        assert!(j.anchor_recovery_plan(&mut store).is_err());
        assert_eq!(authority.calls, 1);
    }
    #[test]
    fn durable_start_stages_pool_and_book_until_anchor_publication() {
        use crate::lifecycle::{
            AccessReview, Limits, Surface,
            process::{
                Error as ProcessError,
                admission::{self, Authority},
            },
        };
        use crate::{
            Binding, Capabilities, Mode, ModelId, NegotiationId, Selection, ThreadBinding,
            ThreadOrigin,
        };
        use ai_domain::{ConversationId, Support, Version, WorkspaceId};
        struct Store {
            head: Anchor,
            fail: bool,
        }
        impl AnchorStore for Store {
            fn current(&mut self) -> Result<Anchor, Error> {
                Ok(self.head)
            }
            fn compare_and_swap(&mut self, old: Anchor, new: Anchor) -> Result<(), Error> {
                if self.fail || self.head != old {
                    return Err(Error::Stale);
                }
                self.head = new;
                Ok(())
            }
        }
        struct Principal(bool);
        impl ScopedRecoveryAuthority for Principal {
            fn revalidate(&mut self, _: &ScopedRecoveryReview, _: u64) -> Result<(), Error> {
                if self.0 { Ok(()) } else { Err(Error::Review) }
            }
        }
        impl Authority for Principal {
            fn revalidate(
                &mut self,
                _: &SelectionReview,
                _: &Segment,
                _: &AccessReview,
                _: u64,
            ) -> Result<(), ProcessError> {
                if self.0 {
                    Ok(())
                } else {
                    Err(ProcessError::Review)
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let account = key("a");
        let scope = Scope {
            owner: account.owner.clone(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let snapshot = AccountSnapshot {
            key: account.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let model = ModelId::parse("model").unwrap();
        let negotiated = Negotiated {
            account: account.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("fresh").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let binding = Binding::admit(
            Selection {
                scope: scope.clone(),
                account: account.clone(),
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &snapshot,
            &negotiated,
            3,
        )
        .unwrap();
        let segment = Segment {
            thread: ThreadBinding::new(
                ThreadId::parse("thread").unwrap(),
                binding.clone(),
                ThreadOrigin::New,
            )
            .unwrap(),
            workspace_revision: [7; 32],
            policy_revision: [4; 32],
            history: [9; 32],
            generation: 1,
        };
        let access = AccessReview {
            binding,
            surface: Surface::CodexAppServer,
            release: [2; 32],
            profile_root: [1; 32],
            native_identity: [6; 32],
            policy_revision: [4; 32],
            evidence: ev("access"),
            reviewed_at_ms: 3,
            expires_at_ms: 30,
            distribution_authorized: true,
        };
        let selection = || SelectionReview {
            snapshot: snapshot.clone(),
            scope: scope.clone(),
            generation: 1,
            profile: [1; 32],
            identity: [6; 32],
            release: [2; 32],
            policy: [4; 32],
            run: RunId::parse("run").unwrap(),
            observed_ms: 3,
            expires_ms: 30,
            evidence: ev("selection"),
            confirmed: true,
            registry_verified: true,
            official_route_verified: true,
            zero_additional_api_cost: true,
        };
        let limits = Limits {
            workers: 1,
            startup_ms: 10,
            run_ms: 20,
            idle_ms: 5,
            stop_ms: 5,
        };
        for mode in ["failed", "good", "recovery-cas", "restart"] {
            let fail = mode == "failed";
            let path = dir.path().join(mode);
            let mut j = Journal::create(&path, [9; 32]).unwrap();
            registered(&mut j, &account);
            let mut store = Store {
                head: j.anchor().unwrap(),
                fail,
            };
            let mut pool = Pool::new([8; 32], limits, 0).unwrap();
            let mut book = Book::new([8; 32], 0).unwrap();
            book.register(&mut pool, 3, segment.clone(), ev("book"), true)
                .unwrap();
            assert!(
                admission::reserve_new(
                    &mut pool,
                    &mut book,
                    &mut j,
                    &mut store,
                    &mut Principal(false),
                    3,
                    segment.clone(),
                    selection(),
                    access.clone(),
                    negotiated.clone(),
                    None
                )
                .is_err()
            );
            assert!(pool.views().is_empty());
            assert_eq!(j.anchor().unwrap(), store.head);
            let result = admission::reserve_new(
                &mut pool,
                &mut book,
                &mut j,
                &mut store,
                &mut Principal(true),
                3,
                segment.clone(),
                selection(),
                access.clone(),
                negotiated.clone(),
                None,
            );
            if fail {
                assert!(result.is_err());
                assert!(pool.views().is_empty());
                assert!(book.pending_run(segment.thread.id()).is_none());
                assert!(j.require_published(&mut store).is_err());
            } else {
                let permit = result.unwrap();
                assert_eq!(permit.anchor(), store.head);
                assert_eq!(pool.views()[0].worker, permit.start().worker);
                assert_eq!(
                    book.pending_run(segment.thread.id()).unwrap().run,
                    permit.start().run
                );
                assert!(j.check_run(&account, 1, &permit.start().run).is_ok());
                let mut recovery = ScopedRecoveryReview {
                    anchor: store.head,
                    segment: segment.clone(),
                    run: permit.start().run.clone(),
                    generation: 1,
                    profile: [1; 32],
                    identity: [6; 32],
                    release: [2; 32],
                    worker: Some(permit.start().worker),
                    observed_ms: 4,
                    expires_ms: 20,
                    evidence: ev("recover"),
                    physical: ev("physical"),
                    effects: ev("effects"),
                    registry: ev("revoked-registry"),
                    history_review: ev("history-review"),
                    history: [10; 32],
                    workspace: [7; 32],
                };
                drop(permit);
                assert!(
                    j.recover_scoped(
                        &mut store,
                        &mut pool,
                        &mut book,
                        4,
                        &recovery,
                        &mut Principal(false)
                    )
                    .is_err()
                );
                assert_eq!(pool.views().len(), 1);
                assert!(book.pending_run(segment.thread.id()).is_some());
                recovery.effects = recovery.physical.clone();
                assert!(
                    j.recover_scoped(
                        &mut store,
                        &mut pool,
                        &mut book,
                        4,
                        &recovery,
                        &mut Principal(true)
                    )
                    .is_err()
                );
                recovery.effects = ev("effects");
                if mode == "recovery-cas" {
                    store.fail = true;
                    assert!(
                        j.recover_scoped(
                            &mut store,
                            &mut pool,
                            &mut book,
                            4,
                            &recovery,
                            &mut Principal(true)
                        )
                        .is_err()
                    );
                    assert!(j.require_published(&mut store).is_err());
                    assert_eq!(pool.views().len(), 1);
                    assert!(book.pending_run(segment.thread.id()).is_some());
                    continue;
                }
                if mode == "restart" {
                    drop(j);
                    j = Journal::open(&path, [9; 32]).unwrap();
                    pool = Pool::new([11; 32], limits, 4).unwrap();
                    book = Book::new([11; 32], 4).unwrap();
                    recovery.worker = None;
                }
                let anchor = j
                    .recover_scoped(
                        &mut store,
                        &mut pool,
                        &mut book,
                        4,
                        &recovery,
                        &mut Principal(true),
                    )
                    .unwrap();
                assert_eq!(anchor, store.head);
                assert!(pool.views().is_empty());
                if mode == "restart" {
                    assert_eq!(pool.retired().count(), 0);
                } else {
                    assert!(pool.retired().next().unwrap().reconciliation.is_some());
                }
                assert!(book.pending_run(segment.thread.id()).is_none());
                let v = j.view(&account).unwrap().unwrap();
                assert_eq!(v.status, Status::Revoked);
                assert_eq!(v.generation, 2);
                assert!(!v.held);
                assert!(
                    j.recover_scoped(
                        &mut store,
                        &mut pool,
                        &mut book,
                        5,
                        &recovery,
                        &mut Principal(true)
                    )
                    .is_err()
                );
                drop(j);
                let j = Journal::open(&path, [9; 32]).unwrap();
                assert_eq!(j.anchor().unwrap(), anchor);
                assert!(!j.view(&account).unwrap().unwrap().held);
                assert!(j.state.evidence.contains("physical"));
                assert!(j.state.evidence.contains("history-review"));
            }
        }
    }
    #[test]
    fn registration_requires_published_activation_and_removal_requires_logout() {
        struct Store(Anchor);
        impl AnchorStore for Store {
            fn current(&mut self) -> Result<Anchor, Error> {
                Ok(self.0)
            }
            fn compare_and_swap(&mut self, old: Anchor, new: Anchor) -> Result<(), Error> {
                if self.0 != old {
                    return Err(Error::Stale);
                }
                self.0 = new;
                Ok(())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let account = key("a");
        let k = Key::from(&account);
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.append(1, &ev("claim"), enroll(&account, [1; 32]))
            .unwrap();
        j.append(
            2,
            &ev("staged"),
            Change::StageRegistration {
                key: k.clone(),
                generation: 1,
                claim: "claim".into(),
                fingerprint: [5; 32],
                identity: [6; 32],
                identity_evidence: "identity".into(),
                exit_evidence: "exit".into(),
            },
        )
        .unwrap();
        let mut store = Store(j.anchor().unwrap());
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        let list = j
            .list_accounts(&mut store, &account.owner, None, 16)
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, Status::RegistrationPending);
        let (pending, claim, staged, anchor) = j
            .pending_registration_review(&mut store, &account)
            .unwrap()
            .unwrap();
        assert_eq!(pending.status, Status::RegistrationPending);
        assert_eq!(pending.identity, Some([6; 32]));
        assert_eq!(claim, ev("claim"));
        assert_eq!(staged, ev("staged"));
        assert_eq!(anchor, store.0);
        let mut stale = Store(store.0);
        stale.0.sequence = 0;
        assert!(j.pending_registration_review(&mut stale, &account).is_err());
        assert!(
            j.pending_registration_review(&mut store, &key("missing"))
                .unwrap()
                .is_none()
        );
        assert!(list[0].held);
        assert_eq!(
            j.published_registration_receipt(&mut store, &account)
                .unwrap(),
            Some(ev("staged"))
        );
        assert!(
            j.list_accounts(&mut store, &OwnerId::parse("other").unwrap(), None, 16)
                .unwrap()
                .is_empty()
        );
        assert!(
            j.append(
                3,
                &ev("bad-run"),
                Change::Acquire {
                    key: k.clone(),
                    generation: 1,
                    run: "run".into()
                }
            )
            .is_err()
        );
        let mut activation = ActivationReview {
            account: account.clone(),
            generation: 1,
            claim: ev("claim"),
            staged: ev("staged"),
            anchor: store.0,
            evidence: ev("activated"),
            observed_ms: 3,
            expires_ms: 20,
            registry_verified: false,
            native_profile_verified: true,
            no_live_workers: true,
        };
        assert!(j.commit_activation(&mut store, 3, &activation).is_err());
        activation.registry_verified = true;
        j.commit_activation(&mut store, 3, &activation).unwrap();
        assert_eq!(j.view(&account).unwrap().unwrap().status, Status::Ready);
        assert!(j.commit_activation(&mut store, 3, &activation).is_err());
        assert!(
            j.pending_registration_review(&mut store, &account)
                .unwrap()
                .is_none()
        );
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(
            j.published_registration_receipt(&mut store, &account)
                .unwrap(),
            Some(ev("staged"))
        );
        let mut removal = RemovalReview {
            account: account.clone(),
            generation: 1,
            anchor: store.0,
            evidence: ev("removed"),
            observed_ms: 4,
            expires_ms: 20,
            confirmed: true,
            registry_removed: true,
            credentials_removed: true,
            profile_cleanup_verified: true,
            no_live_workers: true,
            effects_resolved: true,
        };
        assert!(j.commit_remove(&mut store, 4, &removal).is_err());
        j.commit_revoke(&mut store, 4, &account, 1, true, &ev("revoke"))
            .unwrap();
        j.commit_reconcile(
            &mut store,
            5,
            &ReconcileReview {
                account: account.clone(),
                generation: 2,
                evidence: ev("logout"),
                confirmed: true,
                exit_verified: true,
                effects_resolved: true,
                registry_revocation_verified: true,
                logout_verified: true,
            },
        )
        .unwrap();
        removal.generation = 3;
        removal.anchor = store.0;
        removal.credentials_removed = false;
        assert!(j.commit_remove(&mut store, 6, &removal).is_err());
        removal.credentials_removed = true;
        j.commit_remove(&mut store, 6, &removal).unwrap();
        assert!(
            j.list_accounts(&mut store, &account.owner, None, 16)
                .unwrap()
                .is_empty()
        );
        assert_eq!(j.view(&account).unwrap().unwrap().status, Status::Removed);
        assert!(j.append(7, &ev("new"), enroll(&account, [8; 32])).is_err());
        assert!(
            j.commit_revoke(&mut store, 7, &account, 4, true, &ev("again"))
                .is_err()
        );
    }
    #[test]
    fn manual_switch_persists_old_thread_fence_and_recovers_exact_destination() {
        use crate::lifecycle::Limits;
        use crate::{
            Binding, Capabilities, Mode, ModelId, NegotiationId, Selection, ThreadBinding,
            ThreadOrigin,
        };
        use ai_domain::{ConversationId, Support, Version, WorkspaceId};
        struct Store(Anchor);
        impl AnchorStore for Store {
            fn current(&mut self) -> Result<Anchor, Error> {
                Ok(self.0)
            }
            fn compare_and_swap(&mut self, old: Anchor, new: Anchor) -> Result<(), Error> {
                if self.0 != old {
                    return Err(Error::Stale);
                }
                self.0 = new;
                Ok(())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let a = key("a");
        let b = key("b");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &a);
        j.append(3, &ev("claim-b"), enroll(&b, [8; 32])).unwrap();
        j.append(
            4,
            &ev("registry-b"),
            Change::Register {
                key: Key::from(&b),
                generation: 1,
                claim: "claim-b".into(),
                fingerprint: [5; 32],
                identity: [6; 32],
                identity_evidence: "identity-b".into(),
                exit_evidence: "exit-b".into(),
            },
        )
        .unwrap();
        let scope = Scope {
            owner: a.owner.clone(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let build = |account: &AccountKey, id: &str, origin, generation, history| {
            let snapshot = AccountSnapshot {
                key: account.clone(),
                scope: scope.clone(),
                state: AccountState::Active,
                billing: Billing::Subscription,
                valid_until_ms: 1000,
            };
            let model = ModelId::parse("model").unwrap();
            let n = Negotiated {
                account: account.clone(),
                model: model.clone(),
                revision: NegotiationId::parse("fresh").unwrap(),
                contract: Version::V1,
                valid_until_ms: 1000,
                capabilities: Capabilities {
                    agent: Support::Supported,
                    ..Capabilities::default()
                },
                efforts: vec![],
            };
            let binding = Binding::admit(
                Selection {
                    scope: scope.clone(),
                    account: account.clone(),
                    model,
                    mode: Mode::NativeAgent,
                    effort: None,
                },
                &snapshot,
                &n,
                4,
            )
            .unwrap();
            let segment = Segment {
                thread: ThreadBinding::new(ThreadId::parse(id).unwrap(), binding, origin).unwrap(),
                workspace_revision: [7; 32],
                policy_revision: [4; 32],
                history,
                generation,
            };
            (segment, snapshot, n)
        };
        let (source, _, _) = build(&a, "source", ThreadOrigin::New, 1, [9; 32]);
        let (destination, snapshot, negotiated) = build(
            &b,
            "destination",
            ThreadOrigin::Handoff {
                previous: source.thread.id().clone(),
                review: ev("switch"),
            },
            2,
            [10; 32],
        );
        let mut review = ManualSwitchReview {
            handoff: Handoff {
                source: source.clone(),
                target: destination.clone(),
                kind: Kind::Switch,
                selected: vec![],
                evidence: ev("switch"),
                expires_ms: 30,
                confirmed: true,
                cloud_transfer_confirmed: false,
                cross_project_confirmed: false,
            },
            target: SelectionReview {
                snapshot,
                scope: scope.clone(),
                generation: 1,
                profile: [8; 32],
                identity: [6; 32],
                release: [2; 32],
                policy: [4; 32],
                run: RunId::parse("prospective").unwrap(),
                observed_ms: 5,
                expires_ms: 30,
                evidence: ev("select-b"),
                confirmed: true,
                registry_verified: true,
                official_route_verified: true,
                zero_additional_api_cost: true,
            },
            source_generation: 1,
            observed_ms: 5,
            source_history_verified: true,
            empty_target_verified: false,
            no_live_workers: true,
        };
        let limits = Limits {
            workers: 2,
            startup_ms: 10,
            run_ms: 20,
            idle_ms: 5,
            stop_ms: 5,
        };
        let mut pool = Pool::new([7; 32], limits, 0).unwrap();
        let mut book = Book::new([7; 32], 0).unwrap();
        book.register(&mut pool, 4, source.clone(), ev("book"), true)
            .unwrap();
        let mut store = Store(j.anchor().unwrap());
        assert!(
            j.commit_manual_switch(&mut store, &mut pool, &mut book, 5, &review, &negotiated)
                .is_err()
        );
        assert_eq!(book.view(&scope).unwrap().current, source);
        review.empty_target_verified = true;
        j.commit_manual_switch(&mut store, &mut pool, &mut book, 5, &review, &negotiated)
            .unwrap();
        assert_eq!(book.view(&scope).unwrap().current, destination);
        assert!(pool.views().is_empty());
        assert!(!j.view(&b).unwrap().unwrap().held);
        // A switch authorizes only its exact fresh destination, not
        // another Handoff or the superseded source.
        assert!(j.review_fresh_opening(&mut store,&destination,1).is_ok());
        assert!(j.review_fresh_opening(&mut store,&source,1).is_err());
        assert!(j.review_fresh_opening(&mut store,&destination,2).is_err());
        let mut changed=destination.clone();
        changed.history=[11;32];
        assert!(j.review_fresh_opening(&mut store,&changed,1).is_err());
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert!(
            j.append(
                6,
                &ev("old-run"),
                Change::AcquireScoped {
                    key: Key::from(&a),
                    generation: 1,
                    run: "old-run".into(),
                    claim: Claim {
                        stamp: Stamp::from_segment(&source).unwrap(),
                        previous: None
                    }
                }
            )
            .is_err()
        );
        let mut pool = Pool::new([8; 32], limits, 0).unwrap();
        let mut book = Book::new([8; 32], 0).unwrap();
        book.register(&mut pool, 5, source.clone(), ev("restored-book"), true)
            .unwrap();
        assert!(
            j.recover_manual_switch(&mut store, &mut pool, &mut book, 6, &review, &negotiated)
                .is_err()
        );
        review.target.evidence = ev("fresh-recovery");
        j.recover_manual_switch(&mut store, &mut pool, &mut book, 6, &review, &negotiated)
            .unwrap();
        assert_eq!(book.view(&scope).unwrap().current, destination);
        assert!(
            j.recover_manual_switch(&mut store, &mut pool, &mut book, 6, &review, &negotiated)
                .is_err()
        );
    }
    #[test]
    fn onboarding_fence_retains_claim_and_prevents_reenrollment() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let account = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.append(1, &ev("claim"), enroll(&account, [1; 32]))
            .unwrap();
        j.fence(2, &account, 1, &ev("uncertain")).unwrap();
        let anchor = j.anchor().unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.anchor().unwrap(), anchor);
        let view = j.view(&account).unwrap().unwrap();
        assert_eq!(view.status, Status::Uncertain);
        assert!(view.held);
        assert!(
            j.append(3, &ev("another"), enroll(&account, [2; 32]))
                .is_err()
        );
    }
    #[test]
    fn run_fence_does_not_target_a_different_hold_and_survives_reopen() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let run = RunId::parse("run").unwrap();
        j.append(
            3,
            &ev("acquire"),
            Change::Acquire {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
            },
        )
        .unwrap();
        assert!(
            j.fence_run(4, &k, 1, &RunId::parse("stale").unwrap(), &ev("wrong"))
                .is_err()
        );
        assert!(j.check_run(&k, 1, &run).is_ok());
        j.fence_run(4, &k, 1, &run, &ev("fence")).unwrap();
        drop(j);
        let j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Uncertain);
        assert!(j.view(&k).unwrap().unwrap().held);
        assert!(j.check_run(&k, 1, &run).is_err());
    }
    #[test]
    fn logout_claim_survives_restart_and_requires_exact_generation() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let mut r = crate::codex::wire_v2::logout::Review {
            account: k.clone(),
            generation: 2,
            profile: [1; 32],
            release: [2; 32],
            schema: [3; 32],
            policy: [4; 32],
            identity: [6; 32],
            observed_ms: 2,
            expires_ms: 30,
            evidence: ev("logout"),
            confirmed: true,
        };
        assert!(j.begin_logout(3, &r).is_err());
        j.revoke(3, &k, 1, true, &ev("revoke")).unwrap();
        j.begin_logout(4, &r).unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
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
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let a = key("a");
        let b = key("b");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.append(1, &ev("claim"), enroll(&a, [1; 32])).unwrap();
        assert!(Journal::open(&path, [9; 32]).is_err());
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        let v = j.view(&a).unwrap().unwrap();
        assert_eq!(v.status, Status::Enrolling);
        assert!(v.held);
        assert!(j.append(2, &ev("claim2"), enroll(&b, [1; 32])).is_err());
    }
    #[test]
    fn revoked_generation_fences_run_and_survives_restart() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let run = RunId::parse("run").unwrap();
        j.append(
            3,
            &ev("acquire"),
            Change::Acquire {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
            },
        )
        .unwrap();
        assert!(j.check_run(&k, 1, &run).is_ok());
        j.revoke(4, &k, 1, true, &ev("revoke")).unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert!(j.check_run(&k, 1, &run).is_err());
        let v = j.view(&k).unwrap().unwrap();
        assert_eq!(v.generation, 2);
        assert!(v.held);
        assert!(
            j.release(
                5,
                &ReleaseReview {
                    account: k.clone(),
                    generation: 1,
                    run,
                    evidence: ev("release"),
                    exit_verified: true,
                    effects_resolved: true,
                    checkpoint_verified: true
                }
            )
            .is_err()
        );
        j.reconcile(
            5,
            &ReconcileReview {
                account: k.clone(),
                generation: 2,
                evidence: ev("reconcile"),
                confirmed: true,
                exit_verified: true,
                effects_resolved: true,
                registry_revocation_verified: true,
                logout_verified: true,
            },
        )
        .unwrap();
        let v = j.view(&k).unwrap().unwrap();
        assert_eq!(v.status, Status::LoggedOut);
        assert!(!v.held);
    }
    #[test]
    fn corrupted_or_partial_journal_is_never_repaired_automatically() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        drop(j);
        assert!(Journal::open(&path, [8; 32]).is_err());
        let clean = fs::read(&path).unwrap();
        let mut damaged = clean.clone();
        damaged.pop();
        fs::write(&path, damaged).unwrap();
        assert!(Journal::open(&path, [9; 32]).is_err());
        let altered = String::from_utf8(clean)
            .unwrap()
            .replace("\"generation\":1", "\"generation\":2");
        fs::write(&path, altered).unwrap();
        assert!(Journal::open(&path, [9; 32]).is_err());
    }
    fn stamp() -> Stamp {
        Stamp {
            thread: "thread".into(),
            selection: [8; 32],
            generation: 1,
            workspace: [7; 32],
            policy: [4; 32],
            history: [9; 32],
        }
    }
    fn saved() -> Saved {
        Saved {
            stamp: stamp(),
            profile_generation: 1,
            profile: [1; 32],
            identity: [6; 32],
            release: [2; 32],
            native: [10; 32],
            checkpoint: [11; 32],
            run: "run".into(),
            mapping_evidence: "mapping".into(),
            terminal_evidence: "terminal".into(),
            checkpoint_evidence: "checkpoint".into(),
        }
    }
    #[test]
    fn scoped_run_checkpoint_is_atomic_and_reopens_without_lease() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let claim = Claim {
            stamp: stamp(),
            previous: None,
        };
        j.append(
            3,
            &ev("acquire"),
            Change::AcquireScoped {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
                claim,
            },
        )
        .unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert!(j.view(&k).unwrap().unwrap().held);
        assert!(j.state.checkpoints.is_empty());
        assert!(
            j.append(
                4,
                &ev("wrong"),
                Change::Release {
                    key: Key::from(&k),
                    generation: 1,
                    run: "run".into()
                }
            )
            .is_err()
        );
        let mut wrong = saved();
        wrong.stamp.selection = [99; 32];
        assert!(
            j.append(
                4,
                &ev("wrong"),
                Change::ReleaseCheckpoint {
                    key: Key::from(&k),
                    generation: 1,
                    run: "run".into(),
                    saved: wrong
                }
            )
            .is_err()
        );
        j.append(
            4,
            &ev("release"),
            Change::ReleaseCheckpoint {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
                saved: saved(),
            },
        )
        .unwrap();
        let anchor = j.anchor().unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.anchor().unwrap(), anchor);
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Ready);
        assert!(!j.view(&k).unwrap().unwrap().held);
        let thread = ThreadId::parse("thread").unwrap();
        let v = j.checkpoint_view(anchor, &k, &thread).unwrap().unwrap();
        assert_eq!(v.checkpoint, [11; 32]);
        assert_eq!(v.last_run, RunId::parse("run").unwrap());
        assert!(
            j.checkpoint_view(
                Anchor {
                    sequence: 0,
                    tail: [9; 32]
                },
                &k,
                &thread
            )
            .is_err()
        );
        assert!(
            j.state
                .checkpoints
                .get(&(Key::from(&k), "thread".into()))
                .unwrap()
                .mapping()
                .is_some()
        );
        assert!(
            j.append(
                5,
                &ev("legacy"),
                Change::Acquire {
                    key: Key::from(&k),
                    generation: 1,
                    run: "next".into()
                }
            )
            .is_err()
        );
        assert!(
            j.append(
                5,
                &ev("stale"),
                Change::AcquireScoped {
                    key: Key::from(&k),
                    generation: 1,
                    run: "next".into(),
                    claim: Claim {
                        stamp: stamp(),
                        previous: None
                    }
                }
            )
            .is_err()
        );
        j.append(
            5,
            &ev("next"),
            Change::AcquireScoped {
                key: Key::from(&k),
                generation: 1,
                run: "next".into(),
                claim: Claim {
                    stamp: stamp(),
                    previous: Some([11; 32]),
                },
            },
        )
        .unwrap();
        j.revoke(6, &k, 1, true, &ev("revoke")).unwrap();
        assert!(j.check_run(&k, 1, &RunId::parse("next").unwrap()).is_err());
        assert_ne!(j.anchor().unwrap(), anchor);
        assert!(j.checkpoint_view(j.anchor().unwrap(), &k, &thread).is_err());
    }
    #[test]
    fn recovery_requires_fresh_binding_exact_anchor_and_live_logical_session() {
        use crate::lifecycle::Limits;
        use crate::{
            Binding, Capabilities, Mode, ModelId, NegotiationId, Selection, ThreadBinding,
            ThreadOrigin,
        };
        use ai_domain::{ConversationId, Support, Version, WorkspaceId};
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let scope = Scope {
            owner: k.owner.clone(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: k.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let n = Negotiated {
            account: k.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("fresh").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                resume: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let binding = Binding::admit(
            Selection {
                scope: scope.clone(),
                account: k.clone(),
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &a,
            &n,
            5,
        )
        .unwrap();
        let segment = Segment {
            thread: ThreadBinding::new(
                ThreadId::parse("thread").unwrap(),
                binding,
                ThreadOrigin::New,
            )
            .unwrap(),
            workspace_revision: [7; 32],
            policy_revision: [4; 32],
            history: [9; 32],
            generation: 1,
        };
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let stamp = Stamp::from_segment(&segment).unwrap();
        j.append(
            3,
            &ev("acquire"),
            Change::AcquireScoped {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
                claim: Claim {
                    stamp: stamp.clone(),
                    previous: None,
                },
            },
        )
        .unwrap();
        let mut saved = saved();
        saved.stamp = stamp;
        j.append(
            4,
            &ev("release"),
            Change::ReleaseCheckpoint {
                key: Key::from(&k),
                generation: 1,
                run: "run".into(),
                saved,
            },
        )
        .unwrap();
        let anchor = j.anchor().unwrap();
        drop(j);
        let j = Journal::open(&path, [9; 32]).unwrap();
        let mut pool = Pool::new(
            [2; 32],
            Limits {
                workers: 2,
                startup_ms: 100,
                run_ms: 100,
                idle_ms: 100,
                stop_ms: 100,
            },
            5,
        )
        .unwrap();
        let mut book = Book::new([2; 32], 5).unwrap();
        let mut review = RestoreReview {
            anchor,
            generation: 1,
            profile: [1; 32],
            identity: [6; 32],
            release: [2; 32],
            last_run: RunId::parse("run").unwrap(),
            checkpoint: [11; 32],
            evidence: ev("restore"),
            observed_ms: 5,
            expires_ms: 60,
            confirmed: true,
            ownership_verified: true,
            history_verified: true,
            no_unresolved_effects: true,
            no_live_workers: true,
            registry_verified: true,
            current_segment_verified: true,
            local_session_live: false,
            read_only_profile_verified: true,
        };
        assert!(
            j.restore_checkpoint(5, &review, segment.clone(), &a, &n, &mut pool, &mut book)
                .is_err()
        );
        review.local_session_live = true;
        review.anchor.tail = [0; 32];
        assert!(
            j.restore_checkpoint(5, &review, segment.clone(), &a, &n, &mut pool, &mut book)
                .is_err()
        );
        review.anchor = anchor;
        let mut changed = segment.clone();
        changed.history = [77; 32];
        assert!(
            j.restore_checkpoint(5, &review, changed, &a, &n, &mut pool, &mut book)
                .is_err()
        );
        j.restore_checkpoint(5, &review, segment.clone(), &a, &n, &mut pool, &mut book)
            .unwrap();
        assert_eq!(book.view(&scope).unwrap().current, segment);
        assert!(!book.view(&scope).unwrap().awaiting_checkpoint);
        assert!(pool.views().is_empty());
        assert!(
            j.restore_checkpoint(6, &review, segment, &a, &n, &mut pool, &mut book)
                .is_err()
        );
    }
    #[test]
    fn scoped_active_authority_rechecks_broker_and_exact_binding_and_fences_after_expiry() {
        use crate::lifecycle::WorkerId;
        use crate::{
            Binding, Capabilities, Mode, ModelId, NegotiationId, Selection, ThreadBinding,
            ThreadOrigin,
        };
        use ai_domain::{ConversationId, Support, Version, WorkspaceId};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.log");
        let account = key("a");
        let scope = Scope {
            owner: account.owner.clone(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: account.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let n = Negotiated {
            account: account.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("fresh").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(
            Selection {
                scope,
                account: account.clone(),
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &a,
            &n,
            3,
        )
        .unwrap();
        let segment = Segment {
            thread: ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New)
                .unwrap(),
            workspace_revision: [7; 32],
            policy_revision: [4; 32],
            history: [9; 32],
            generation: 1,
        };
        let lease = Lease {
            worker: WorkerId {
                epoch: [8; 32],
                id: 1,
            },
            run: RunId::parse("run").unwrap(),
            deadline_ms: 20,
        };
        let connection = ConnectionId::parse("connection").unwrap();
        let mut journal = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut journal, &account);
        let claim = Claim {
            stamp: Stamp::from_segment(&segment).unwrap(),
            previous: None,
        };
        journal
            .append(
                3,
                &ev("acquire"),
                Change::AcquireScoped {
                    key: Key::from(&account),
                    generation: 1,
                    run: "run".into(),
                    claim,
                },
            )
            .unwrap();
        let anchor = journal.anchor().unwrap();
        let mut wrong = segment.clone();
        wrong.history = [77; 32];
        assert!(
            ActiveScope::new(
                &journal,
                anchor,
                1,
                wrong,
                lease.clone(),
                connection.clone(),
                4
            )
            .is_err()
        );
        let guard = ActiveScope::new(
            &journal,
            anchor,
            1,
            segment.clone(),
            lease.clone(),
            connection.clone(),
            4,
        )
        .unwrap();
        // A concrete host must fail closed if the independent authority
        // rejects, and must not project data after a durable interruption.
        {
            use crate::codex::wire_v2::auth_events::Fault;
            use crate::codex::wire_v2::{
                Host,
                journal_host::{Authority, JournalHost, Phase},
            };
            use crate::codex::{Method, NativeThreadRef, NativeTurnRef};
            use crate::lifecycle::dispatch::transport::Error as WireError;
            struct Store(Anchor);
            impl AnchorStore for Store {
                fn current(&mut self) -> Result<Anchor, Error> {
                    Ok(self.0)
                }
                fn compare_and_swap(&mut self, old: Anchor, new: Anchor) -> Result<(), Error> {
                    if self.0 != old {
                        return Err(Error::Stale);
                    }
                    self.0 = new;
                    Ok(())
                }
            }
            struct Deny;
            impl Host for Deny {
                fn thread(&mut self, _: &str) -> Result<NativeThreadRef, WireError> {
                    Err(WireError::Unsupported)
                }
                fn turn(&mut self, _: &str) -> Result<NativeTurnRef, WireError> {
                    Err(WireError::Unsupported)
                }
                fn delta(
                    &mut self,
                    _: Method,
                    _: &NativeThreadRef,
                    _: &NativeTurnRef,
                    _: &str,
                    _: &str,
                ) -> Result<EvidenceId, WireError> {
                    Err(WireError::Unsupported)
                }
                fn telemetry_evidence(&mut self, _: Method) -> Result<EvidenceId, WireError> {
                    Err(WireError::Unsupported)
                }
                fn quota_identity_verified(&mut self, _: Digest, _: Option<&str>) -> bool {
                    false
                }
            }
            impl Authority for Deny {
                fn review_park(
                    &mut self,
                    _: &Retention,
                    _: u64,
                    _: u64,
                ) -> Result<ParkReview, WireError> {
                    Err(WireError::Unsupported)
                }
                fn review_successor(
                    &mut self,
                    _: &Retention,
                    _: &Lease,
                    _: u64,
                    _: u64,
                ) -> Result<(SelectionReview, ParkReview), WireError> {
                    Err(WireError::Unsupported)
                }
                fn interruption_evidence(
                    &mut self,
                    _: &ActiveReview<'_>,
                    _: Fault,
                ) -> Result<EvidenceId, WireError> {
                    Err(WireError::Unsupported)
                }
            }
            let mut store = Store(anchor);
            let mut authority = Deny;
            let mut host = JournalHost::attach(
                &mut journal,
                &mut store,
                &mut authority,
                1,
                segment.clone(),
                lease.clone(),
                connection.clone(),
                4,
            )
            .unwrap();
            let review = ActiveReview {
                lease: &lease,
                connection: &connection,
                thread: &segment.thread,
                identity: [6; 32],
                profile: [1; 32],
                release: [2; 32],
                policy: [4; 32],
                now_ms: 4,
            };
            assert_eq!(host.phase(), Phase::Active);
            assert!(host.review_active_authentication(&review).is_err());
            let other = ConnectionId::parse("other").unwrap();
            let stale = ActiveReview {
                connection: &other,
                ..review
            };
            assert_eq!(
                host.fence_active_authentication(&stale, Fault::HostReviewLost),
                Err(WireError::Correlation)
            );
            assert_eq!(host.phase(), Phase::Active);
            let review = ActiveReview {
                connection: &connection,
                ..stale
            };
            assert!(
                host.fence_active_authentication(&review, Fault::HostReviewLost)
                    .is_err()
            );
            assert_eq!(host.phase(), Phase::Blocked);
            assert!(host.review_active_authentication(&review).is_err());
            assert!(host.thread("ignored").is_err());
        }
        let mut review = ActiveReview {
            lease: &lease,
            connection: &connection,
            thread: &segment.thread,
            identity: [6; 32],
            profile: [1; 32],
            release: [2; 32],
            policy: [4; 32],
            now_ms: 4,
        };
        assert!(
            guard
                .check(&journal, anchor, &review, |_, generation| {
                    assert_eq!(generation, 1);
                    Ok(())
                })
                .is_ok()
        );
        assert_eq!(
            guard.check(&journal, anchor, &review, |_, _| Err(Error::Review)),
            Err(Error::Review)
        );
        let other = ConnectionId::parse("other").unwrap();
        review.connection = &other;
        assert!(
            guard
                .check(&journal, anchor, &review, |_, _| panic!(
                    "must not ask broker"
                ))
                .is_err()
        );
        review.connection = &connection;
        review.now_ms = 20;
        assert!(
            guard
                .check(&journal, anchor, &review, |_, _| panic!("expired"))
                .is_err()
        );
        let next = guard.fence(&mut journal, anchor, 20, &ev("fault")).unwrap();
        assert_ne!(next, anchor);
        drop(journal);
        let journal = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(journal.anchor().unwrap(), next);
        assert_eq!(
            journal.view(&account).unwrap().unwrap().status,
            Status::Uncertain
        );
        assert!(journal.check_run(&account, 1, &lease.run).is_err());
    }
    #[test]
    fn parked_checkpoint_retains_hold_and_cannot_reattach_after_reopen() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let account = key("a");
        let k = Key::from(&account);
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &account);
        let claim = Claim {
            stamp: stamp(),
            previous: None,
        };
        let child = ParkIdentity {
            worker_epoch: [1; 32],
            worker_id: 1,
            connection: [2; 32],
        };
        j.append(
            3,
            &ev("acquire"),
            Change::AcquireScoped {
                key: k.clone(),
                generation: 1,
                run: "run".into(),
                claim,
            },
        )
        .unwrap();
        j.append(
            4,
            &ev("park"),
            Change::ParkCheckpoint {
                key: k.clone(),
                generation: 1,
                run: "run".into(),
                saved: saved(),
                child,
            },
        )
        .unwrap();
        assert_eq!(j.view(&account).unwrap().unwrap().status, Status::Parked);
        assert!(j.view(&account).unwrap().unwrap().held);
        assert!(
            j.check_run(&account, 1, &RunId::parse("run").unwrap())
                .is_err()
        );
        let next = Claim {
            stamp: stamp(),
            previous: Some([11; 32]),
        };
        assert!(
            j.append(
                5,
                &ev("other"),
                Change::AcquireScoped {
                    key: k.clone(),
                    generation: 1,
                    run: "next".into(),
                    claim: next.clone()
                }
            )
            .is_err()
        );
        j.live_parks.insert(k.clone(), child);
        let anchor = j.anchor().unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.anchor().unwrap(), anchor);
        assert!(j.live_parks.is_empty());
        assert_eq!(j.view(&account).unwrap().unwrap().status, Status::Parked);
        let mut review = ParkExitReview {
            account: account.clone(),
            generation: 1,
            run: RunId::parse("run").unwrap(),
            child,
            evidence: ev("cleanup"),
            observed_ms: 5,
            expires_ms: 20,
            confirmed: true,
            exit_verified: false,
            effects_resolved: true,
            registry_verified: true,
            checkpoint_verified: true,
        };
        assert!(j.release_parked(5, anchor, &review).is_err());
        review.exit_verified = true;
        let new_anchor = j.release_parked(5, anchor, &review).unwrap();
        assert_eq!(j.view(&account).unwrap().unwrap().status, Status::Ready);
        assert!(
            j.checkpoint_view(new_anchor, &account, &ThreadId::parse("thread").unwrap())
                .unwrap()
                .is_some()
        );
        assert!(j.release_parked(6, new_anchor, &review).is_err());
    }
    #[test]
    fn anchor_publication_requires_exact_cas_and_readback() {
        struct Store {
            head: Anchor,
            refuse: bool,
            forget: bool,
        }
        impl AnchorStore for Store {
            fn current(&mut self) -> Result<Anchor, Error> {
                Ok(self.head)
            }
            fn compare_and_swap(&mut self, previous: Anchor, next: Anchor) -> Result<(), Error> {
                if self.refuse || self.head != previous {
                    return Err(Error::Stale);
                }
                if !self.forget {
                    self.head = next;
                }
                Ok(())
            }
        }
        let a = Anchor {
            sequence: 3,
            tail: [1; 32],
        };
        let b = Anchor {
            sequence: 4,
            tail: [2; 32],
        };
        let mut store = Store {
            head: a,
            refuse: false,
            forget: true,
        };
        assert_eq!(publish_anchor(&mut store, a, b), Err(Error::Uncertain));
        store.forget = false;
        store.refuse = true;
        assert_eq!(publish_anchor(&mut store, a, b), Err(Error::Uncertain));
        store.refuse = false;
        assert_eq!(publish_anchor(&mut store, a, a), Err(Error::Integrity));
        assert!(publish_anchor(&mut store, a, b).is_ok());
        assert_eq!(publish_anchor(&mut store, a, b), Err(Error::Uncertain));
    }
    #[test]
    fn parked_transition_requires_exact_child_checkpoint_and_new_run() {
        let d = tempfile::tempdir().unwrap();
        let mut j = Journal::create(&d.path().join("profiles.log"), [9; 32]).unwrap();
        let account = key("a");
        let k = Key::from(&account);
        registered(&mut j, &account);
        let child = ParkIdentity {
            worker_epoch: [1; 32],
            worker_id: 1,
            connection: [2; 32],
        };
        j.append(
            3,
            &ev("acquire"),
            Change::AcquireScoped {
                key: k.clone(),
                generation: 1,
                run: "run".into(),
                claim: Claim {
                    stamp: stamp(),
                    previous: None,
                },
            },
        )
        .unwrap();
        j.append(
            4,
            &ev("park"),
            Change::ParkCheckpoint {
                key: k.clone(),
                generation: 1,
                run: "run".into(),
                saved: saved(),
                child,
            },
        )
        .unwrap();
        let transition = |run: &str, child, previous| Change::ReacquireParked {
            key: k.clone(),
            generation: 1,
            previous_run: "run".into(),
            run: run.into(),
            claim: Claim {
                stamp: stamp(),
                previous,
            },
            child,
            review_evidence: Some("reuse-review".into()),
        };
        assert!(
            j.append(5, &ev("bad"), transition("run", child, Some([11; 32])))
                .is_err()
        );
        assert!(
            j.append(5, &ev("bad"), transition("next", child, Some([99; 32])))
                .is_err()
        );
        let mut other = child;
        other.worker_id += 1;
        assert!(
            j.append(5, &ev("bad"), transition("next", other, Some([11; 32])))
                .is_err()
        );
        j.append(5, &ev("next"), transition("next", child, Some([11; 32])))
            .unwrap();
        assert!(
            j.check_run(&account, 1, &RunId::parse("next").unwrap())
                .is_ok()
        );
        assert_eq!(j.state.retained_active.get(&k), Some(&child));
        assert!(j.state.evidence.contains("reuse-review"));
        assert!(
            j.check_run(&account, 1, &RunId::parse("run").unwrap())
                .is_err()
        );
        drop(j);
        let j = Journal::open(&path, [9; 32]).unwrap();
        assert!(j.state.evidence.contains("reuse-review"));
    }
    #[test]
    fn no_replay_of_released_run_or_evidence() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        registered(&mut j, &k);
        let c = Change::Acquire {
            key: Key::from(&k),
            generation: 1,
            run: "run".into(),
        };
        j.append(3, &ev("acquire"), c.clone()).unwrap();
        j.release(
            4,
            &ReleaseReview {
                account: k.clone(),
                generation: 1,
                run: RunId::parse("run").unwrap(),
                evidence: ev("release"),
                exit_verified: true,
                effects_resolved: true,
                checkpoint_verified: true,
            },
        )
        .unwrap();
        assert!(j.append(5, &ev("new"), c).is_err());
        assert!(j.revoke(5, &k, 1, true, &ev("release")).is_err());
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Ready);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn retained_private_path_rejects_alias_and_replacement() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        let uid = std::fs::metadata(&dir).unwrap().uid();
        let path = dir.join("profiles.log");
        let alias = dir.join("alias.log");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.bind_private_path(&path, uid).unwrap();
        assert!(j.anchor().is_ok());
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(j.anchor().is_err());
        std::fs::remove_file(&alias).unwrap();
        std::fs::rename(&path, &alias).unwrap();
        std::fs::copy(&alias, &path).unwrap();
        assert!(j.anchor().is_err());
        assert!(j.append(1, &ev("claim"), enroll(&key("a"), [1; 32])).is_err());
    }
    #[test]
    fn ambiguous_onboarding_never_becomes_ready_by_reconciliation() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("profiles.log");
        let k = key("a");
        let mut j = Journal::create(&path, [9; 32]).unwrap();
        j.append(1, &ev("claim"), enroll(&k, [1; 32])).unwrap();
        j.fence(2, &k, 1, &ev("fence")).unwrap();
        drop(j);
        let mut j = Journal::open(&path, [9; 32]).unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Uncertain);
        j.reconcile(
            3,
            &ReconcileReview {
                account: k.clone(),
                generation: 1,
                evidence: ev("reconcile"),
                confirmed: true,
                exit_verified: true,
                effects_resolved: true,
                registry_revocation_verified: true,
                logout_verified: false,
            },
        )
        .unwrap();
        assert_eq!(j.view(&k).unwrap().unwrap().status, Status::Revoked);
        assert!(j.append(4, &ev("new"), enroll(&k, [2; 32])).is_err());
    }
}
