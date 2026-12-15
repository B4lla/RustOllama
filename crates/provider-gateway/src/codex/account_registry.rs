//! Durable principal-local Codex registration authority. Separate from the
//! profile journal: both independent anchors must agree before selection.
//! No token, OAuth URL, provider user ID, email or raw filesystem path is
//! stored. Physical/account proof must come from the trusted platform host.
use super::{anchor_store::Protection, checkpoint::Anchor, profile_journal::{AnchorStore, Journal, Status, SelectionReview, ActivationReview}, wire_v2::{auth, startup}};
use crate::{AccountKey, lifecycle::{Digest, process::{self, onboarding}}};
use ai_domain::{EvidenceId, OwnerId};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACCOUNTS: usize = 256;
const MAX_TTL: u64 = 600_000;
type Error = process::Error;
type Result<T> = std::result::Result<T, Error>;

fn hash(domain: &[u8], fields: &[&[u8]]) -> Digest {
    let mut h = Sha256::new();
    h.update(domain);
    for f in fields { h.update((f.len() as u64).to_le_bytes()); h.update(f); }
    h.finalize().into()
}
fn evidence(kind: &str, digest: Digest) -> Result<EvidenceId> {
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    EvidenceId::parse(&format!("codex-{kind}-{hex}")).map_err(|_| Error::Review)
}
fn genesis(owner: &OwnerId, id: Digest) -> Anchor {
    Anchor { sequence: 0, tail: hash(b"rust-ai/codex-registry/v1", &[owner.as_str().as_bytes(), &id]) }
}
/// Use this only to initialize a NEW independently protected anchor.
pub fn initial_anchor(owner: &OwnerId, id: Digest) -> Result<Anchor> {
    if id == [0;32] { return Err(Error::Review); }
    Ok(genesis(owner, id))
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase { Claimed, Staged, Confirmed, Fenced, Retired }
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    account: String,
    generation: u64,
    profile: Digest,
    path: Digest,
    fingerprint: Digest,
    release: Digest,
    schema: Digest,
    policy: Digest,
    identity: Option<Digest>,
    claim: String,
    staged: Option<String>,
    identity_evidence: Option<String>,
    exit_evidence: Option<String>,
    local_anchor: Option<(u64, Digest)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retirement: Option<(String, u64, Digest)>,
    expires: u64,
    phase: Phase,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record { seq: u64, previous: Digest, now: u64, row: Row }
#[derive(Clone)]
struct State { anchor: Anchor, now: u64, rows: BTreeMap<String, Row> }

fn same_claim(a: &Row, b: &Row) -> bool {
    a.account == b.account && a.generation == b.generation && a.profile == b.profile
        && a.path == b.path && a.fingerprint == b.fingerprint && a.release == b.release
        && a.schema == b.schema && a.policy == b.policy && a.claim == b.claim && a.expires == b.expires
}
fn apply(state: &mut State, record: Record, bytes: &[u8]) -> Result<()> {
    let row = record.row;
    if state.anchor.sequence.checked_add(1) != Some(record.seq)
        || state.anchor.tail != record.previous || record.now < state.now
        || row.generation != 1 || row.account.is_empty()
        || [row.profile, row.path, row.fingerprint, row.release, row.schema, row.policy].contains(&[0;32])
        || crate::AccountId::parse(&row.account).is_err() || EvidenceId::parse(&row.claim).is_err()
        || (!matches!(row.phase, Phase::Fenced | Phase::Retired) && record.now >= row.expires)
        || (row.phase != Phase::Retired && row.retirement.is_some())
    { return Err(Error::Review); }
    match (state.rows.get(&row.account), row.phase) {
        (None, Phase::Claimed) => {
            if state.rows.len() >= MAX_ACCOUNTS || row.identity.is_some() || row.staged.is_some()
                || row.identity_evidence.is_some() || row.exit_evidence.is_some() || row.local_anchor.is_some()
                || state.rows.values().any(|r| r.profile == row.profile || r.path == row.path
                    || matches!(r.phase, Phase::Claimed | Phase::Staged | Phase::Fenced))
                || row.expires.saturating_sub(record.now) > MAX_TTL
            { return Err(Error::Review); }
        }
        (Some(old), Phase::Staged) if old.phase == Phase::Claimed && same_claim(old, &row) => {
            let identity = row.identity.filter(|d| *d != [0;32]).ok_or(Error::Review)?;
            let stage = row.staged.as_ref().ok_or(Error::Review)?;
            let auth = row.identity_evidence.as_ref().ok_or(Error::Review)?;
            let exit = row.exit_evidence.as_ref().ok_or(Error::Review)?;
            if [stage, auth, exit].iter().any(|s| EvidenceId::parse(s.as_str()).is_err() || s.as_str() == row.claim.as_str())
                || stage == auth || stage == exit || auth == exit || row.local_anchor.is_some()
                || state.rows.values().any(|r| r.account != row.account && r.phase != Phase::Retired && r.identity == Some(identity))
            { return Err(Error::Review); }
        }
        (Some(old), Phase::Confirmed) if old.phase == Phase::Staged && same_claim(old, &row) => {
            let (seq, tail) = row.local_anchor.ok_or(Error::Review)?;
            if seq == 0 || tail == [0;32] || old.identity != row.identity || old.staged != row.staged
                || old.identity_evidence != row.identity_evidence || old.exit_evidence != row.exit_evidence
            { return Err(Error::Review); }
        }
        (Some(old), Phase::Fenced) if !matches!(old.phase, Phase::Fenced | Phase::Retired) && same_claim(old, &row) => {
            let mut expected = old.clone(); expected.phase = Phase::Fenced;
            if expected != row { return Err(Error::Review); }
        }
        (Some(old), Phase::Retired) if old.phase != Phase::Retired && same_claim(old, &row) => {
            let (proof, _, tail) = row.retirement.as_ref().ok_or(Error::Review)?;
            if EvidenceId::parse(proof).is_err() || proof == &row.claim || *tail == [0;32]
                || row.staged.as_ref() == Some(proof) || row.identity_evidence.as_ref() == Some(proof) {
                return Err(Error::Review);
            }
            let mut expected = old.clone();
            expected.phase = Phase::Retired;
            expected.retirement = row.retirement.clone();
            if expected != row { return Err(Error::Review); }
        }
        _ => return Err(Error::Review),
    }
    state.rows.insert(row.account.clone(), row);
    state.anchor = Anchor { sequence: record.seq, tail: hash(b"rust-ai/codex-registry-record/v1", &[&record.previous, bytes]) };
    state.now = record.now;
    Ok(())
}
fn scan(bytes: &[u8], initial: Anchor) -> Result<State> {
    if bytes.len() > MAX_BYTES || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
        return Err(Error::Review);
    }
    let mut state = State { anchor: initial, now: 0, rows: BTreeMap::new() };
    if !bytes.is_empty() {
        let records = bytes.strip_suffix(b"\n").ok_or(Error::Review)?;
        for line in records.split(|b| *b == b'\n') {
            let record: Record = serde_json::from_slice(line).map_err(|_| Error::Review)?;
            apply(&mut state, record, line)?;
        }
    }
    Ok(state)
}
fn checked<P: Protection>(path: &Path, file: &File, protection: &mut P) -> Result<()> {
    if !path.is_absolute() || fs::canonicalize(path).map_err(|_| Error::Path)? != path
        || fs::symlink_metadata(path).map_err(|_| Error::Path)?.file_type().is_symlink()
        || !file.metadata().map_err(|_| Error::Io)?.is_file()
    { return Err(Error::Path); }
    protection.review(path, file).map_err(|_| Error::Review)
}
fn read(file: &mut File) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0)).map_err(|_| Error::Io)?;
    let mut bytes = Vec::new();
    (&mut *file).take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(|_| Error::Io)?;
    if bytes.len() > MAX_BYTES { return Err(Error::Limit); }
    Ok(bytes)
}

/// The external anchor is supplied by the principal, never inferred from
/// this file. Any append/publication ambiguity permanently poisons this
/// instance; reopening requires independent recovery, not truncation.
pub struct Registry<P: Protection, S: AnchorStore> {
    owner: OwnerId, initial: Anchor, path: PathBuf, file: File,
    protection: P, anchors: S, state: State, poisoned: bool,
}
impl<P: Protection, S: AnchorStore> Registry<P,S> {
    pub fn create(path: &Path, owner: OwnerId, id: Digest, mut protection: P, mut anchors: S) -> Result<Self> {
        let initial = initial_anchor(&owner, id)?;
        if anchors.current().map_err(|_| Error::Review)? != initial { return Err(Error::Review); }
        let parent = path.parent().ok_or(Error::Path)?;
        if !path.is_absolute() || fs::canonicalize(parent).map_err(|_| Error::Path)? != parent { return Err(Error::Path); }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let file = options.open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Review)?;
        checked(path, &file, &mut protection)?;
        file.sync_all().map_err(|_| Error::Io)?;
        #[cfg(unix)] File::open(parent).and_then(|f| f.sync_all()).map_err(|_| Error::Io)?;
        Ok(Self { owner, initial, path: path.into(), file, protection, anchors,
            state: scan(&[], initial)?, poisoned: false })
    }
    pub fn open(path: &Path, owner: OwnerId, id: Digest, mut protection: P, mut anchors: S) -> Result<Self> {
        let initial = initial_anchor(&owner, id)?;
        let mut file = OpenOptions::new().read(true).write(true).open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Review)?;
        checked(path, &file, &mut protection)?;
        let state = scan(&read(&mut file)?, initial)?;
        if anchors.current().map_err(|_| Error::Review)? != state.anchor { return Err(Error::Review); }
        Ok(Self { owner, initial, path: path.into(), file, protection, anchors, state, poisoned: false })
    }
    fn verify(&mut self) -> Result<()> {
        if self.poisoned { return Err(Error::Review); }
        let result = (|| {
            checked(&self.path, &self.file, &mut self.protection)?;
            let actual = scan(&read(&mut self.file)?, self.initial)?;
            if actual.anchor != self.state.anchor || self.anchors.current().map_err(|_| Error::Review)? != actual.anchor {
                return Err(Error::Review);
            }
            Ok(())
        })();
        if result.is_err() { self.poisoned = true; }
        result
    }
    fn append(&mut self, now: u64, row: Row) -> Result<Anchor> {
        self.verify()?;
        let previous = self.state.anchor;
        let record = Record { seq: previous.sequence.checked_add(1).ok_or(Error::Limit)?,
            previous: previous.tail, now, row };
        let bytes = serde_json::to_vec(&record).map_err(|_| Error::Review)?;
        let mut next = self.state.clone();
        apply(&mut next, record, &bytes)?;
        let result = (|| {
            let len = self.file.metadata().map_err(|_| Error::Io)?.len();
            if len.saturating_add(bytes.len() as u64).saturating_add(1) > MAX_BYTES as u64 { return Err(Error::Limit); }
            self.file.seek(SeekFrom::End(0)).map_err(|_| Error::Io)?;
            self.file.write_all(&bytes).and_then(|_| self.file.write_all(b"\n"))
                .and_then(|_| self.file.sync_all()).map_err(|_| Error::Io)?;
            self.anchors.compare_and_swap(previous, next.anchor).map_err(|_| Error::Review)?;
            self.state = next;
            self.verify()?;
            Ok(self.state.anchor)
        })();
        if result.is_err() { self.poisoned = true; }
        result
    }
    pub fn owner(&self) -> &OwnerId { &self.owner }
    fn key(&self, account: &AccountKey) -> Result<String> {
        if account.owner != self.owner || account.provider.as_str() != "codex" { return Err(Error::Review); }
        Ok(account.account.as_str().to_owned())
    }
    fn claim(&mut self, prepared: &onboarding::Prepared, now: u64) -> Result<EvidenceId> {
        let review = prepared.review();
        let account = self.key(&review.account)?;
        let path = hash(b"rust-ai/codex-profile-path/v1", &[prepared.profile().to_str().ok_or(Error::Path)?.as_bytes()]);
        let fingerprint = prepared.fingerprint();
        let claim = evidence("claim", hash(b"rust-ai/codex-claim/v1", &[&self.state.anchor.tail, &fingerprint]))?;
        self.append(now, Row { account, generation: 1, profile: review.profile_root, path, fingerprint,
            release: review.release, schema: review.schema, policy: review.policy_revision, identity: None,
            claim: claim.as_str().into(), staged: None, identity_evidence: None, exit_evidence: None,
            local_anchor: None, retirement: None, expires: review.expires_ms, phase: Phase::Claimed })?;
        Ok(claim)
    }
    fn check(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId, now: u64) -> Result<()> {
        self.verify()?;
        let key = self.key(&prepared.review().account)?;
        let row = self.state.rows.get(&key).ok_or(Error::Review)?;
        if row.claim != claim.as_str() || row.fingerprint != prepared.fingerprint()
            || !matches!(row.phase, Phase::Claimed | Phase::Staged)
            || now < self.state.now || now >= row.expires { return Err(Error::Review); }
        Ok(())
    }
    fn stage(&mut self, registration: &onboarding::Registration, now: u64) -> Result<EvidenceId> {
        self.verify()?;
        let r = &registration.receipt;
        let key = self.key(r.account())?;
        let mut row = self.state.rows.get(&key).cloned().ok_or(Error::Review)?;
        if row.phase != Phase::Claimed || row.claim != registration.claim.as_str()
            || row.fingerprint != registration.fingerprint || row.profile != r.profile_root()
            || row.release != r.release() || row.schema != r.schema() || row.policy != r.policy_revision()
            || r.verified_ms() > now || now >= row.expires { return Err(Error::Review); }
        let stage = evidence("staged", hash(b"rust-ai/codex-stage/v1", &[&self.state.anchor.tail, &r.identity()]))?;
        row.phase = Phase::Staged; row.identity = Some(r.identity());
        row.staged = Some(stage.as_str().into());
        row.identity_evidence = Some(r.evidence().as_str().into());
        row.exit_evidence = Some(registration.exit_evidence.as_str().into());
        self.append(now, row)?;
        Ok(stage)
    }
    fn confirm(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId, staged: &EvidenceId,
        local: Anchor, now: u64, platform_evidence: EvidenceId) -> Result<ActivationReview> {
        self.check(prepared, claim, now)?;
        let key = self.key(&prepared.review().account)?;
        let mut row = self.state.rows.get(&key).cloned().ok_or(Error::Review)?;
        if row.phase != Phase::Staged || row.staged.as_deref() != Some(staged.as_str())
            || platform_evidence == *claim || platform_evidence == *staged
            || row.exit_evidence.as_deref() == Some(platform_evidence.as_str())
            || row.identity_evidence.as_deref() == Some(platform_evidence.as_str()) { return Err(Error::Review); }
        row.phase = Phase::Confirmed; row.local_anchor = Some((local.sequence, local.tail));
        let expires_ms = row.expires;
        let generation = row.generation;
        self.append(now, row)?;
        Ok(ActivationReview { account: prepared.review().account.clone(), generation,
            claim: claim.clone(), staged: staged.clone(), anchor: local, evidence: platform_evidence,
            observed_ms: now, expires_ms, registry_verified: true, native_profile_verified: true, no_live_workers: true })
    }
    fn fence(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId, now: u64) -> Result<()> {
        self.verify()?;
        let key = self.key(&prepared.review().account)?;
        let mut row = self.state.rows.get(&key).cloned().ok_or(Error::Review)?;
        if row.claim != claim.as_str() || row.fingerprint != prepared.fingerprint() { return Err(Error::Review); }
        if row.phase == Phase::Fenced { return Ok(()); }
        row.phase = Phase::Fenced;
        self.append(now.max(self.state.now), row)?;
        Ok(())
    }
    /// Exact abandoned enrollment, not an arbitrary filesystem path.
    pub(crate) fn cleanup_target(&mut self, account: &AccountKey) -> Result<CleanupTarget> {
        self.verify()?;
        let key = self.key(account)?;
        let row = self.state.rows.get(&key).ok_or(Error::Review)?;
        if !matches!(row.phase, Phase::Claimed | Phase::Staged | Phase::Fenced) {
            return Err(Error::Review);
        }
        Ok(CleanupTarget { account: account.clone(), generation: row.generation,
            profile: row.profile, path_digest: row.path, fingerprint: row.fingerprint,
            claim: EvidenceId::parse(&row.claim).map_err(|_| Error::Review)?,
            registry_anchor: self.state.anchor })
    }

    /// Called only by the central Service after verified revocation, local
    /// logout/cleanup publication and an independent physical proof.
    pub(crate) fn retire_verified(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        account: &AccountKey, proof: &EvidenceId, now: u64, allow_missing: bool,
    ) -> Result<()> {
        self.verify()?;
        let key = self.key(account)?;
        let mut row = self.state.rows.get(&key).cloned().ok_or(Error::Review)?;
        let local = journal.require_published(store).map_err(|_| Error::Review)?;
        let view = journal.view(account).map_err(|_| Error::Review)?;
        if row.phase == Phase::Retired { return Ok(()); }
        match view {
            Some(view) if !view.held && matches!(view.status, Status::LoggedOut | Status::Removed)
                && view.profile == row.profile && view.generation >= row.generation => {}
            // A claim may have been abandoned before the first local
            // enrollment record. A staged local registration cannot vanish.
            None if allow_missing && row.phase != Phase::Confirmed && row.local_anchor.is_none() => {}
            _ => return Err(Error::Review),
        }
        row.phase = Phase::Retired;
        row.retirement = Some((proof.as_str().into(), local.sequence, local.tail));
        self.append(now, row)?;
        Ok(())
    }

    /// Startup only: neither old worker ownership nor an incomplete
    /// enrollment may be inferred from persisted rows. Every local slot
    /// must have a matching central record, except a fully retired slot.
    pub fn startup_ready(&mut self, journal: &Journal, store: &mut impl AnchorStore) -> Result<bool> {
        self.verify()?;
        let head=journal.require_published(store).map_err(|_| Error::Review)?;
        let mut after = None;
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let page = journal.list_accounts(store, &self.owner, after.as_ref(), 32).map_err(|_| Error::Review)?;
            for item in &page {
                let key = AccountKey { owner: self.owner.clone(),
                    provider: crate::ProviderId::parse("codex").map_err(|_| Error::Review)?,
                    account: item.account.clone() };
                let Some(row) = self.state.rows.get(item.account.as_str()) else { return Ok(false); };
                seen.insert(item.account.as_str().to_owned());
                let view = journal.view(&key).map_err(|_| Error::Review)?.ok_or(Error::Review)?;
                if view.held || row.profile != view.profile || row.release != view.release
                    || row.schema != view.schema || row.policy != view.policy { return Ok(false); }
                match (row.phase, view.status) {
                    (Phase::Confirmed, Status::Ready) => {
                        if row.identity != view.identity || row.generation != view.generation
                            || !registered_ancestor(journal,head,row.local_anchor)? { return Ok(false); }
                    }
                    (Phase::Confirmed, Status::Revoked | Status::LoggedOut | Status::Removed) => {
                        if row.identity != view.identity || view.generation < row.generation
                            || !registered_ancestor(journal,head,row.local_anchor)? { return Ok(false); }
                    }
                    (Phase::Retired, Status::LoggedOut | Status::Removed) => {}
                    _ => return Ok(false),
                }
            }
            if page.len() < 32 { break; }
            after = page.last().map(|row| row.account.clone());
            if seen.len() > MAX_ACCOUNTS { return Ok(false); }
        }
        // Removed slots are deliberately hidden by the public picker.
        // Confirmed rows must be visible; retired rows may be absent only
        // after checked cleanup, never because an enrollment was forgotten.
        for row in self.state.rows.values() {
            match row.phase {
                Phase::Confirmed if seen.contains(&row.account) => {}
                Phase::Retired => {
                    let key=AccountKey{owner:self.owner.clone(),
                        provider:crate::ProviderId::parse("codex").map_err(|_|Error::Review)?,
                        account:crate::AccountId::parse(&row.account).map_err(|_|Error::Review)?};
                    let Some((_,sequence,tail))=&row.retirement else{return Ok(false);};
                    if *sequence>head.sequence||!journal.contains_anchor(Anchor{sequence:*sequence,tail:*tail})
                        .map_err(|_|Error::Review)?{return Ok(false);}
                    match journal.view(&key).map_err(|_|Error::Review)?{
                        Some(view) if !view.held && matches!(view.status,Status::LoggedOut|Status::Removed)
                            &&view.profile==row.profile&&view.generation>=row.generation
                            &&row.identity.is_none_or(|id|view.identity==Some(id))=>{},
                        // Only an abandoned claim with a recorded cleanup
                        // and no local staged registration can be absent.
                        None if row.local_anchor.is_none()=>{},
                        _=>return Ok(false),
                    }
                }
                _=>return Ok(false),
            }
        }
        Ok(true)
    }

    /// Metadata-only account picker check. Pending/uncertain central
    /// enrollment blocks inference across the principal until reconciliation.
    pub fn review_ready(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        account: &AccountKey) -> Result<bool> {
        self.verify()?;
        let key = self.key(account)?;
        if self.state.rows.values().any(|r| !matches!(r.phase, Phase::Confirmed | Phase::Retired)) { return Ok(false); }
        let Some(row) = self.state.rows.get(&key) else { return Ok(false); };
        let local = journal.require_published(store).map_err(|_| Error::Review)?;
        let Some(view) = journal.view(account).map_err(|_| Error::Review)? else { return Ok(false); };
        Ok(row.phase == Phase::Confirmed && view.status == Status::Ready && !view.held
            && view.generation == row.generation && view.identity == row.identity
            && view.profile == row.profile && view.schema == row.schema
            && view.release == row.release && view.policy == row.policy
            && registered_ancestor(journal,local,row.local_anchor)?)
    }

    /// Central confirmation alone is not authorization. The current local
    /// profile must be Ready, anchored, identical and unheld.
    pub fn review_selection(&mut self, journal: &Journal, store: &mut impl AnchorStore,
        selection: &SelectionReview, now: u64) -> Result<()> {
        if !self.review_ready(journal, store, &selection.snapshot.key)? { return Err(Error::Review); }
        let key = self.key(&selection.snapshot.key)?;
        let row = self.state.rows.get(&key).ok_or(Error::Review)?;
        let local = journal.require_published(store).map_err(|_| Error::Review)?;
        let view = journal.view(&selection.snapshot.key).map_err(|_| Error::Review)?.ok_or(Error::Review)?;
        if row.phase != Phase::Confirmed || row.generation != selection.generation
            || row.profile != selection.profile || row.identity != Some(selection.identity)
            || row.release != selection.release || row.policy != selection.policy
            || view.status != Status::Ready || view.held || view.generation != row.generation
            || view.identity != row.identity || view.profile != row.profile || view.schema != row.schema
            || view.release != row.release || view.policy != row.policy
            || !registered_ancestor(journal,local,row.local_anchor)?
            || now < selection.observed_ms || now >= selection.expires_ms
        { return Err(Error::Review); }
        Ok(())
    }
}

/// A later local sequence alone cannot establish that the specific
/// staged registration was ever present in this journal.
fn registered_ancestor(journal:&Journal,head:Anchor,staged:Option<(u64,Digest)>)->Result<bool>{
    let Some((sequence,tail))=staged else{return Ok(false);};
    if sequence>=head.sequence{return Ok(false);}
    journal.contains_anchor(Anchor{sequence,tail}).map_err(|_|Error::Review)
}

/// Independent proof for abandoned enrollment cleanup. The implementation
/// must verify no owned processes/browser callbacks remain, native logout
/// or removal of that exact profile's credentials, and resolved effects.
pub struct CleanupTarget {
    pub account: AccountKey, pub generation: u64, pub profile: Digest,
    pub path_digest: Digest, pub fingerprint: Digest, pub claim: EvidenceId,
    pub registry_anchor: Anchor,
}
pub trait CleanupAuthority {
    fn verify_cleanup(&mut self, target: &CleanupTarget, now: u64) -> Result<EvidenceId>;
}

/// Actual platform checks remain distinct from the durable registry.
/// Implementations must authenticate the official account response against
/// the exact contained child, verify official OAuth URL/client/redirect,
/// and obtain physical exit/activation evidence independently.
pub trait Platform: auth::Host {
    fn verify_initialized(&mut self, prepared: &onboarding::Prepared, response: &startup::InitializeResponse) -> bool;
    fn verify_exit(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId,
        exit: onboarding::Exit, successful_login: bool, now: u64) -> Result<EvidenceId>;
    fn verify_activation(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId,
        staged: &EvidenceId, anchor: Anchor, now: u64) -> Result<EvidenceId>;
    fn uncertainty(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId);
}
pub struct EnrollmentHost<'a, P: Protection, S: AnchorStore, H: Platform> {
    registry: &'a mut Registry<P,S>, platform: &'a mut H, last_now: u64,
}
impl<'a, P: Protection, S: AnchorStore, H: Platform> EnrollmentHost<'a,P,S,H> {
    pub fn new(registry: &'a mut Registry<P,S>, platform: &'a mut H) -> Self {
        Self { registry, platform, last_now: 0 }
    }
}
impl<P: Protection, S: AnchorStore, H: Platform> auth::Host for EnrollmentHost<'_,P,S,H> {
    fn revalidate(&mut self, review: &auth::Review, now: u64) -> bool {
        if now < self.last_now || self.registry.key(&review.account).is_err() || self.registry.verify().is_err() { return false; }
        self.last_now = now;
        self.platform.revalidate(review, now)
    }
    fn verify_oauth_url(&mut self, url: &str, review: &auth::Review) -> bool { self.platform.verify_oauth_url(url, review) }
    fn open_browser(&mut self, url: &str) -> std::result::Result<(), auth::Error> { self.platform.open_browser(url) }
    fn verify_account(&mut self, review: &auth::Review, account: auth::AccountView<'_>)
        -> std::result::Result<auth::Verification, auth::Error> { self.platform.verify_account(review, account) }
}
impl<P: Protection, S: AnchorStore, H: Platform> onboarding::Host for EnrollmentHost<'_,P,S,H> {
    fn claim_launch(&mut self, prepared: &onboarding::Prepared, now: u64) -> Result<EvidenceId> { self.registry.claim(prepared, now) }
    fn check_claim(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId, now: u64) -> bool {
        self.last_now = self.last_now.max(now);
        self.registry.check(prepared, claim, now).is_ok()
    }
    fn launch_uncertain(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId) {
        if self.registry.fence(prepared, claim, self.last_now).is_err() { self.registry.poisoned = true; }
        self.platform.uncertainty(prepared, claim);
    }
    fn uncertainty_evidence(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId, now: u64) -> Result<EvidenceId> {
        self.registry.fence(prepared, claim, now)?;
        evidence("fence", self.registry.state.anchor.tail)
    }
    fn stage_registration(&mut self, registration: &onboarding::Registration, now: u64) -> Result<EvidenceId> {
        self.registry.stage(registration, now)
    }
    fn confirm_registration(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId,
        staged: &EvidenceId, anchor: Anchor, now: u64) -> Result<ActivationReview> {
        let proof = self.platform.verify_activation(prepared, claim, staged, anchor, now)?;
        self.registry.confirm(prepared, claim, staged, anchor, now, proof)
    }
    fn verify_initialized(&mut self, prepared: &onboarding::Prepared, response: &startup::InitializeResponse) -> bool {
        self.platform.verify_initialized(prepared, response)
    }
    fn verify_exit(&mut self, prepared: &onboarding::Prepared, claim: &EvidenceId,
        exit: onboarding::Exit, successful_login: bool, now: u64) -> Result<EvidenceId> {
        self.registry.check(prepared, claim, now)?;
        self.platform.verify_exit(prepared, claim, exit, successful_login, now)
    }
}

/// Concrete Unix file protection for use with this registry and its anchor
/// store. The UID comes from the authenticated daemon, not a wire request.
/// Private parent and file must be the same objects as their live handles.
#[cfg(unix)]
pub struct PrivateOwnerProtection { uid: u32 }
#[cfg(unix)]
impl PrivateOwnerProtection {
    pub fn new(uid: u32) -> Self { Self { uid } }
}
#[cfg(unix)]
impl Protection for PrivateOwnerProtection {
    fn review(&mut self, path: &Path, file: &File) -> std::result::Result<(), super::profile_journal::Error> {
        use std::os::unix::fs::MetadataExt;
        use super::profile_journal::Error as E;
        let parent = path.parent().ok_or(E::Path)?;
        let a = fs::symlink_metadata(path).map_err(|_| E::Path)?;
        let b = file.metadata().map_err(|_| E::Io)?;
        let dir = fs::symlink_metadata(parent).map_err(|_| E::Path)?;
        if !path.is_absolute() || fs::canonicalize(parent).map_err(|_| E::Path)? != parent
            || fs::canonicalize(path).map_err(|_| E::Path)? != path
            || !dir.is_dir() || !a.is_file() || !b.is_file() || a.file_type().is_symlink()
            || a.uid() != self.uid || b.uid() != self.uid || dir.uid() != self.uid
            || a.dev() != b.dev() || a.ino() != b.ino() || a.nlink() != 1 || b.nlink() != 1
            || a.mode() & 0o077 != 0 || b.mode() & 0o077 != 0 || dir.mode() & 0o077 != 0 {
            return Err(E::Path);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn row(account: &str, profile: Digest) -> Row {
        Row { account: account.into(), generation: 1, profile, path: profile, fingerprint: [2;32],
            release: [3;32], schema: [4;32], policy: [5;32], identity: None,
            claim: "claim".into(), staged: None, identity_evidence: None, exit_evidence: None,
            local_anchor: None, retirement: None, expires: 1000, phase: Phase::Claimed }
    }
    fn add(state: &mut State, row: Row, now: u64) -> Result<Vec<u8>> {
        let record = Record { seq: state.anchor.sequence + 1, previous: state.anchor.tail, now, row };
        let bytes = serde_json::to_vec(&record).unwrap();
        apply(state, record, &bytes)?;
        Ok(bytes)
    }
    #[test]
    fn exclusive_claim_stage_confirm_and_replay() {
        let initial = initial_anchor(&OwnerId::parse("owner").unwrap(), [1;32]).unwrap();
        let mut state = scan(&[], initial).unwrap();
        let one = row("first", [9;32]);
        let mut log = add(&mut state, one.clone(), 1).unwrap();
        log.push(b'\n');
        assert!(add(&mut state, row("second", [8;32]), 2).is_err());
        let mut staged = one.clone();
        staged.phase = Phase::Staged; staged.identity = Some([7;32]);
        staged.staged = Some("stage".into()); staged.identity_evidence = Some("identity".into());
        staged.exit_evidence = Some("exit".into());
        let mut confirmed = staged.clone(); confirmed.phase = Phase::Confirmed;
        confirmed.local_anchor = Some((2, [6;32]));
        assert!(add(&mut state, confirmed.clone(), 2).is_err());
        log.extend(add(&mut state, staged, 3).unwrap()); log.push(b'\n');
        log.extend(add(&mut state, confirmed, 4).unwrap()); log.push(b'\n');
        assert!(add(&mut state, row("alias", [9;32]), 5).is_err());
        log.extend(add(&mut state, row("second", [8;32]), 5).unwrap()); log.push(b'\n');
        let replay = scan(&log, initial).unwrap();
        assert_eq!(replay.anchor, state.anchor);
        assert!(scan(&log[..log.len()-1], initial).is_err());
        let mut fenced = state.rows.get("second").unwrap().clone(); fenced.phase = Phase::Fenced;
        add(&mut state, fenced, 6).unwrap();
        assert!(add(&mut state, row("third", [10;32]), 7).is_err());
        let mut retired = state.rows.get("second").unwrap().clone();
        retired.phase = Phase::Retired; retired.retirement = Some(("cleanup".into(), 4, [11;32]));
        add(&mut state, retired, 1100).unwrap();
        let mut third = row("third", [10;32]); third.expires = 2000;
        assert!(add(&mut state, third, 1101).is_ok());
    }
}
