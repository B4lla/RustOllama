//! Durable local route policy and one-shot admission ledger.
//! A private Unix directory and authenticated host are required. No rollback
//! protection against restoring an older filesystem snapshot is claimed.
use crate::{
    distributed::Digest,
    rpc_inventory::{Observation, Query},
    rpc_journal::{self, Event, Journal, Lease},
    rpc_mtls::{self, Admission, Issuer, Request, TrustReview},
    rpc_relay::{Budget, End as RelayEnd, RateLimits, Report},
    rpc_route_policy::{Candidate, Policy},
    rpc_sessions::{self, InterfaceBudget, Registry},
    rpc_supervisor::{Absence, NodeState, Participant, View},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const VERSION: u16 = 1;
const STATE: &str = "rpc-route-ledger.json";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ROUTES: usize = 128;
const MAX_ATTEMPTS: usize = 1024;
const MAX_TRUST: usize = 256;

#[derive(Debug)]
pub enum Error {
    Invalid,
    Replay,
    Denied,
    Recovery,
    Capacity,
    Corrupt,
    Quarantined,
    Storage(io::Error),
    Journal(rpc_journal::Error),
    Session(rpc_sessions::Error),
    Transport(rpc_mtls::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteReview {
    pub id: u64,
    pub interface: u64,
    pub peer: Digest,
    pub source: IpAddr,
    pub destination: IpAddr,
    pub review: Digest,
}

impl RouteReview {
    fn matches(self, candidate: Candidate) -> bool {
        self.id == candidate.id
            && self.interface == candidate.interface
            && self.peer == candidate.peer
            && self.source == candidate.source
            && self.destination == candidate.destination
            && self.review == candidate.review
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    participant: Participant,
    absence: Option<Absence>,
    #[serde(default)]
    trust: Option<TrustReview>,
}

/// Persist only metadata. Legacy entries are never promoted to Ready.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Custody {
    #[default]
    Legacy,
    Pending,
    Ready,
    Deleting,
    Deleted,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustEntry {
    review: TrustReview,
    retired: bool,
    #[serde(default)]
    custody: Custody,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    revision: u64,
    budget: InterfaceBudget,
    routes: Vec<RouteReview>,
    revoked_routes: Vec<u64>,
    revoked_peers: Vec<Digest>,
    attempts: Vec<Attempt>,
    #[serde(default)]
    trust: Vec<TrustEntry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u16,
    digest: Digest,
    payload: String,
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

fn valid_participant(p: Participant) -> bool {
    let f = p.fence;
    f.run.incarnation != 0
        && f.run.job != 0
        && f.node != 0
        && f.peer_epoch != 0
        && f.generation != 0
        && p.reservation != [0; 32]
        && p.data.is_some_and(|d| {
            d.link != 0
                && d.grant != [0; 32]
                && d.route_evidence != [0; 32]
                && d.isolation_review != [0; 32]
        })
}

fn valid_absence(p: Participant, a: Absence) -> bool {
    a.fence == p.fence
        && a.reservation == p.reservation
        && a.data == p.data
        && a.process_absence != [0; 32]
        && a.reservation_release != [0; 32]
        && a.data_closed.is_some_and(|d| d != [0; 32])
}

fn validate(saved: &Saved) -> Result<(), Error> {
    if saved.revision == 0
        || saved.routes.is_empty()
        || saved.routes.len() > MAX_ROUTES
        || saved.attempts.len() > MAX_ATTEMPTS
        || saved.trust.len() > MAX_TRUST
        || saved.revoked_routes.len() > MAX_ROUTES
        || saved.revoked_peers.len() > MAX_ROUTES
    {
        return Err(Error::Corrupt);
    }
    for (i, route) in saved.routes.iter().enumerate() {
        if route.id == 0
            || route.interface != saved.budget.interface
            || route.peer == [0; 32]
            || route.review == [0; 32]
            || !private(route.source)
            || !private(route.destination)
            || route.source == route.destination
            || route.source.is_ipv4() != route.destination.is_ipv4()
            || saved.routes[..i].iter().any(|r| r.id == route.id)
        {
            return Err(Error::Corrupt);
        }
    }
    for (i, id) in saved.revoked_routes.iter().enumerate() {
        if !saved.routes.iter().any(|r| r.id == *id)
            || saved.revoked_routes[..i].contains(id)
        {
            return Err(Error::Corrupt);
        }
    }
    for (i, peer) in saved.revoked_peers.iter().enumerate() {
        if !saved.routes.iter().any(|r| r.peer == *peer)
            || saved.revoked_peers[..i].contains(peer)
        {
            return Err(Error::Corrupt);
        }
    }
    let mut previous = 0;
    for (i, entry) in saved.trust.iter().enumerate() {
        let t = entry.review;
        if t.generation <= previous || t.peer_epoch == 0 || t.expires_at == 0
            || (matches!(entry.custody, Custody::Deleting | Custody::Deleted) && !entry.retired)
            || [t.evidence, t.ca_set, t.local_pin, t.peer_pin].contains(&[0; 32])
            || t.local_pin == t.peer_pin
            || !saved.routes.iter().any(|route| route.peer == t.peer_pin)
            || saved.trust[..i].iter().any(|old| {
                old.review.evidence == t.evidence
                    || (!old.retired && !entry.retired
                        && old.review.peer_pin == t.peer_pin && old.review.side == t.side)
            })
        {
            return Err(Error::Corrupt);
        }
        previous = t.generation;
    }
    for (i, attempt) in saved.attempts.iter().enumerate() {
        let p = attempt.participant;
        let data = p.data.ok_or(Error::Corrupt)?;
        if !valid_participant(p)
            || !saved.routes.iter().any(|r| r.id == data.link && r.review == data.route_evidence)
            || attempt.absence.is_some_and(|a| !valid_absence(p, a))
            || attempt.trust.is_some_and(|t| {
                t.peer_epoch != p.fence.peer_epoch
                    || !saved.trust.iter().any(|entry| entry.review == t)
                    || !saved.routes.iter().any(|r| r.id == data.link && r.peer == t.peer_pin)
            })
            || saved.attempts[..i].iter().any(|a| {
                a.participant.fence == p.fence
                    || a.participant.data.is_some_and(|d| d.grant == data.grant)
            })
        {
            return Err(Error::Corrupt);
        }
    }
    Ok(())
}

fn write(root: &Path, saved: &Saved, initial: bool) -> Result<(), Error> {
    validate(saved)?;
    let path = root.join(STATE);
    if !initial && !fs::symlink_metadata(&path)?.is_file() {
        return Err(Error::Corrupt);
    }
    let payload = serde_json::to_string(saved).map_err(|_| Error::Corrupt)?;
    let digest = Sha256::digest(payload.as_bytes()).into();
    let bytes = serde_json::to_vec(&Envelope { version: VERSION, digest, payload })
        .map_err(|_| Error::Corrupt)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::Capacity);
    }
    let mut stage = NamedTempFile::new_in(root)?;
    stage.write_all(&bytes)?;
    stage.as_file().sync_all()?;
    if initial {
        stage.persist_noclobber(&path).map_err(|e| e.error)?;
    } else {
        stage.persist(&path).map_err(|e| e.error)?;
    }
    File::open(root)?.sync_all()?;
    Ok(())
}

fn read(root: &Path) -> Result<Saved, Error> {
    let path = root.join(STATE);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(Error::Corrupt);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::Capacity);
    }
    let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|_| Error::Corrupt)?;
    let actual: Digest = Sha256::digest(envelope.payload.as_bytes()).into();
    if envelope.version != VERSION || envelope.digest != actual {
        return Err(Error::Corrupt);
    }
    let saved = serde_json::from_str(&envelope.payload).map_err(|_| Error::Corrupt)?;
    validate(&saved)?;
    Ok(saved)
}

/// A relay report is local evidence only. Even Complete is not a remote
/// absence or successful inference receipt.
fn report_event(view: &View, participant: Participant, report: &Report) -> Result<Option<Event<'static>>, Error> {
    let data = participant.data.ok_or(Error::Invalid)?;
    if report.fence != participant.fence
        || report.link != data.link
        || report.channel_evidence == [0; 32]
    {
        return Err(Error::Denied);
    }
    let node = view.nodes.iter().find(|node| {
        node.participant.fence == participant.fence
            && node.participant.reservation == participant.reservation
            && node.participant.data == participant.data
    }).ok_or(Error::Denied)?;
    if node.state == NodeState::Absent || report.end == RelayEnd::Complete {
        return Ok(None);
    }
    Ok(Some(if report.end == RelayEnd::Revoked {
        Event::Revoked(participant.fence)
    } else {
        Event::Disconnected(participant.fence)
    }))
}

/// Offline persisted metadata, not live interface or session health.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedgerSummary {
    pub revision: u64,
    pub interface: u64,
    pub routes: usize,
    pub revoked_routes: usize,
    pub revoked_peers: usize,
    pub attempts: usize,
    pub pending_cleanup: usize,
    pub trust_reviews: usize,
    pub retired_reviews: usize,
    pub ready_keys: usize,
}

/// Inspect an existing closed ledger under its exclusive lock without
/// recovery, trust retirement, admission, or exposing identity material.
pub fn inspect(root: &Path) -> Result<LedgerSummary, Error> {
    let (root, _lease) = rpc_journal::lock(root, false).map_err(Error::Journal)?;
    let saved = read(&root)?;
    Ok(LedgerSummary {
        revision: saved.revision,
        interface: saved.budget.interface,
        routes: saved.routes.len(),
        revoked_routes: saved.revoked_routes.len(),
        revoked_peers: saved.revoked_peers.len(),
        attempts: saved.attempts.len(),
        pending_cleanup: saved.attempts.iter().filter(|a| a.absence.is_none()).count(),
        trust_reviews: saved.trust.len(),
        retired_reviews: saved.trust.iter().filter(|t| t.retired).count(),
        ready_keys: saved.trust.iter().filter(|t| t.custody == Custody::Ready).count(),
    })
}

/// Positive local registry observation, not remote absence. Only the ledger
/// can construct this token; a consumed admission cannot be issued again.
#[derive(Debug)]
pub struct LocalGrantClosed {
    participant: Participant,
    evidence: Digest,
}
impl LocalGrantClosed {
    pub fn participant(&self) -> Participant { self.participant }
    pub fn evidence(&self) -> Digest { self.evidence }
}

/// Dedicated private directory (not the F20 supervisor journal directory).
/// Route rotations append a fresh ID/review after old attempts are reconciled.
/// Never delete or recreate this directory to reset replay tombstones.
pub struct Ledger {
    root: PathBuf,
    _lease: Lease,
    saved: Saved,
    registry: Registry,
    issuer: Issuer,
    recovering: bool,
    quarantined: bool,
}

impl Drop for Ledger {
    fn drop(&mut self) {
        // Signal outstanding local permits before releasing the file lease.
        // The successor must still reconcile actual closure/absence.
        let _ = self.registry.close();
    }
}

impl Ledger {
    pub fn begin(root: &Path, budget: InterfaceBudget, routes: Vec<RouteReview>) -> Result<Self, Error> {
        let (root, lease) = rpc_journal::lock(root, true).map_err(Error::Journal)?;
        let registry = Registry::new(budget).map_err(Error::Session)?;
        let issuer = Issuer::new(MAX_ATTEMPTS).map_err(Error::Transport)?;
        let saved = Saved {
            revision: 1,
            budget,
            routes,
            revoked_routes: Vec::new(),
            revoked_peers: Vec::new(),
            attempts: Vec::new(),
            trust: Vec::new(),
        };
        write(&root, &saved, true)?;
        Ok(Self {
            root, _lease: lease, saved, registry, issuer,
            recovering: false, quarantined: false,
        })
    }

    pub fn recover(root: &Path) -> Result<Self, Error> {
        let (root, lease) = rpc_journal::lock(root, false).map_err(Error::Journal)?;
        let mut saved = read(&root)?;
        // Old monotonic deadlines are not valid in a new process epoch.
        if saved.trust.iter().any(|entry| !entry.retired) {
            for entry in &mut saved.trust {
                entry.retired = true;
            }
            saved.revision = saved.revision.checked_add(1).ok_or(Error::Capacity)?;
            write(&root, &saved, false)?;
        }
        let registry = Registry::new(saved.budget).map_err(Error::Session)?;
        for route in &saved.routes {
            if saved.revoked_routes.contains(&route.id) {
                registry.revoke_route(route.id, route.review).map_err(Error::Session)?;
            }
        }
        for peer in &saved.revoked_peers {
            registry.revoke_peer(*peer).map_err(Error::Session)?;
        }
        Ok(Self {
            root, _lease: lease, saved, registry,
            issuer: Issuer::new(MAX_ATTEMPTS).map_err(Error::Transport)?,
            recovering: true, quarantined: false,
        })
    }

    fn live(&self) -> Result<(), Error> {
        if self.quarantined { Err(Error::Quarantined) } else { Ok(()) }
    }

    fn commit(&mut self, mut next: Saved) -> Result<(), Error> {
        self.live()?;
        next.revision = self.saved.revision.checked_add(1).ok_or(Error::Capacity)?;
        if let Err(error) = write(&self.root, &next, false) {
            self.quarantined = true;
            let _ = self.registry.close();
            return Err(error);
        }
        self.saved = next;
        Ok(())
    }

    pub fn pending_cleanup(&self) -> Result<Vec<Participant>, Error> {
        self.live()?;
        Ok(self.saved.attempts.iter().filter(|a| a.absence.is_none())
            .map(|a| a.participant).collect())
    }

    /// The host must authenticate the receipt, including positive remote
    /// process absence, grant closure and reservation return.
    pub fn confirm_absence(&mut self, absence: Absence) -> Result<(), Error> {
        self.live()?;
        let mut next = self.saved.clone();
        let attempt = next.attempts.iter_mut()
            .find(|a| a.participant.fence == absence.fence).ok_or(Error::Invalid)?;
        if !valid_absence(attempt.participant, absence) {
            return Err(Error::Invalid);
        }
        if let Some(previous) = attempt.absence {
            return if previous == absence { Ok(()) } else { Err(Error::Invalid) };
        }
        let grant = attempt.participant.data.ok_or(Error::Invalid)?.grant;
        if self.registry.is_active(grant).map_err(Error::Session)? {
            return Err(Error::Recovery);
        }
        attempt.absence = Some(absence);
        self.commit(next)
    }

    /// Explicit host transition after recovery; never retries an old attempt.
    pub fn enable_after_recovery(&mut self) -> Result<(), Error> {
        self.live()?;
        if self.saved.attempts.iter().any(|a| a.absence.is_none()) {
            return Err(Error::Recovery);
        }
        self.recovering = false;
        Ok(())
    }

    pub fn revoke_route(&mut self, id: u64) -> Result<usize, Error> {
        self.live()?;
        let route = *self.saved.routes.iter().find(|r| r.id == id).ok_or(Error::Invalid)?;
        if !self.saved.revoked_routes.contains(&id) {
            let mut next = self.saved.clone();
            next.revoked_routes.push(id);
            self.commit(next)?;
        }
        self.registry.revoke_route(id, route.review).map_err(Error::Session)
    }

    pub fn revoke_peer(&mut self, peer: Digest) -> Result<usize, Error> {
        self.live()?;
        if !self.saved.routes.iter().any(|r| r.peer == peer) {
            return Err(Error::Invalid);
        }
        if !self.saved.revoked_peers.contains(&peer) {
            let mut next = self.saved.clone();
            next.revoked_peers.push(peer);
            self.commit(next)?;
        }
        self.registry.revoke_peer(peer).map_err(Error::Session)
    }

    /// Cancel an exact consumed attempt locally without asserting absence.
    pub fn stop_attempt(&self, participant: Participant) -> Result<bool, Error> {
        self.live()?;
        let attempt = self.saved.attempts.iter()
            .find(|a| a.participant == participant).ok_or(Error::Denied)?;
        let grant = attempt.participant.data.ok_or(Error::Invalid)?.grant;
        self.registry.revoke_grant(grant).map_err(Error::Session)
    }

    /// Revoke the exact one-shot admission and observe its local session
    /// registry after revocation. A recovered empty registry is NOT proof
    /// of old OS effects having stopped. No release or receipt is recorded.
    pub fn observe_local_grant_closed(&self, participant: Participant) -> Result<Option<LocalGrantClosed>, Error> {
        self.live()?;
        if self.recovering { return Err(Error::Recovery); }
        let entry = self.saved.attempts.iter().find(|a| a.participant == participant && a.absence.is_none())
            .ok_or(Error::Denied)?;
        let grant = entry.participant.data.ok_or(Error::Invalid)?.grant;
        self.registry.revoke_grant(grant).map_err(Error::Session)?;
        if self.registry.is_active(grant).map_err(Error::Session)? {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(&participant).map_err(|_| Error::Corrupt)?;
        let mut h = Sha256::new();
        h.update(b"rustollama.f23.local-grant-registry-closed.v1");
        h.update(bytes);
        Ok(Some(LocalGrantClosed { participant, evidence: h.finalize().into() }))
    }

    pub fn local_usage(&self) -> Result<rpc_sessions::Usage, Error> {
        self.live()?;
        self.registry.usage().map_err(Error::Session)
    }

    /// Append a fresh route identity after revocation and positive cleanup
    /// of every old attempt. The host must authenticate the new review.
    /// No peer revocation is lifted, and old IDs/digests are never reused.
    pub fn rotate_route(&mut self, previous: u64, replacement: RouteReview) -> Result<(), Error> {
        self.live()?;
        if self.recovering {
            return Err(Error::Recovery);
        }
        let old = self.saved.routes.iter().find(|r| r.id == previous).ok_or(Error::Invalid)?;
        if !self.saved.revoked_routes.contains(&previous)
            || self.saved.revoked_peers.contains(&old.peer)
            || replacement.peer != old.peer
            || replacement.interface != old.interface
            || self.saved.routes.iter().any(|r| r.id == replacement.id || r.review == replacement.review)
        {
            return Err(Error::Denied);
        }
        if self.saved.attempts.iter().any(|a| {
            a.absence.is_none() && a.participant.data.is_some_and(|d| d.link == previous)
        }) {
            return Err(Error::Recovery);
        }
        if self.saved.routes.len() >= MAX_ROUTES {
            return Err(Error::Capacity);
        }
        let mut next = self.saved.clone();
        next.routes.push(replacement);
        validate(&next).map_err(|_| Error::Invalid)?;
        self.commit(next)
    }

    /// Check a host-observed route during a live session. Stale or changed
    /// observations revoke the exact reviewed route durably. The caller must
    /// schedule observations and authenticate their provenance.
    pub fn monitor_route(
        &mut self,
        candidate: Candidate,
        query: Query,
        reviewed: &Observation,
        latest: &Observation,
        now: u64,
        max_age: u64,
    ) -> Result<usize, Error> {
        self.live()?;
        if !self.saved.routes.iter().any(|r| r.matches(candidate)) {
            return Err(Error::Denied);
        }
        if self.saved.revoked_routes.contains(&candidate.id)
            || self.saved.revoked_peers.contains(&candidate.peer)
            || candidate.expires_at <= now
            || candidate.observed_at > now
            || reviewed.revalidate(latest, candidate, query, now, max_age).is_err()
        {
            return self.revoke_route(candidate.id);
        }
        Ok(0)
    }

    /// Bridge a trusted local relay report to the matching durable F20 run.
    /// Cancel the exact local grant before reporting failure to the journal.
    /// No report is accepted as process absence or reservation return.
    pub fn observe_relay(
        &mut self,
        journal: &mut Journal,
        report: &Report,
        now: u64,
    ) -> Result<(), Error> {
        self.live()?;
        let attempt = self.saved.attempts.iter()
            .find(|a| a.participant.fence == report.fence).ok_or(Error::Denied)?;
        let participant = attempt.participant;
        let view = journal.view().map_err(Error::Journal)?;
        if let Some(event) = report_event(&view, participant, report)? {
            let grant = participant.data.ok_or(Error::Invalid)?.grant;
            self.registry.revoke_grant(grant).map_err(Error::Session)?;
            journal.event(event, now).map_err(Error::Journal)?;
        }
        Ok(())
    }

    /// Copy an exact positive absence already persisted by the F20 journal.
    /// Both journals remain independently crash-recoverable; repeating this
    /// transfer is safe and never emits a Start or releases a remote resource.
    pub fn reconcile_journal(&mut self, journal: &Journal) -> Result<usize, Error> {
        self.live()?;
        let view = journal.view().map_err(Error::Journal)?;
        let pending = self.pending_cleanup()?;
        let mut count = 0;
        for participant in pending {
            let Some(node) = view.nodes.iter().find(|n| n.participant.fence == participant.fence) else {
                continue;
            };
            if node.state != NodeState::Absent {
                continue;
            }
            let absence = node.absence.ok_or(Error::Denied)?;
            if !valid_absence(participant, absence) {
                return Err(Error::Denied);
            }
            self.confirm_absence(absence)?;
            count += 1;
        }
        Ok(count)
    }

    /// Metadata-only trust registration from an externally authenticated authority.
    /// No key storage or implicit approval from a presented certificate.
    pub fn register_trust(&mut self, review: TrustReview, now: u64) -> Result<(), Error> {
        self.live()?;
        if self.recovering {
            return Err(Error::Recovery);
        }
        if review.expires_at <= now
            || self.saved.revoked_peers.contains(&review.peer_pin)
            || !self.saved.routes.iter().any(|r| {
                r.peer == review.peer_pin && !self.saved.revoked_routes.contains(&r.id)
            })
            || self.saved.trust.iter().any(|entry| {
                entry.review.generation >= review.generation
                    || entry.review.evidence == review.evidence
                    || (!entry.retired && entry.review.peer_pin == review.peer_pin
                        && entry.review.side == review.side)
            })
        {
            return Err(Error::Denied);
        }
        if self.saved.attempts.iter().any(|a| {
            a.absence.is_none() && a.participant.data.is_some_and(|data| {
                self.saved.routes.iter().any(|r| r.id == data.link && r.peer == review.peer_pin)
            })
        }) {
            return Err(Error::Recovery);
        }
        if self.saved.trust.len() >= MAX_TRUST {
            return Err(Error::Capacity);
        }
        let mut next = self.saved.clone();
        next.trust.push(TrustEntry { review, retired: false, custody: Custody::Pending });
        validate(&next).map_err(|_| Error::Invalid)?;
        self.commit(next)
    }

    /// Persist retirement before signalling local cancellation. Never release
    /// a reservation or infer remote absence from the cancellation.
    pub fn retire_trust(&mut self, evidence: Digest, generation: u64) -> Result<usize, Error> {
        self.live()?;
        let mut next = self.saved.clone();
        let entry = next.trust.iter_mut().find(|e| {
            e.review.evidence == evidence && e.review.generation == generation
        }).ok_or(Error::Denied)?;
        let review = entry.review;
        if !entry.retired {
            entry.retired = true;
            self.commit(next)?;
        }
        let mut count = 0;
        for attempt in self.saved.attempts.iter().filter(|a| a.trust == Some(review)) {
            let grant = attempt.participant.data.ok_or(Error::Corrupt)?.grant;
            count += usize::from(self.registry.revoke_grant(grant).map_err(Error::Session)?);
        }
        Ok(count)
    }

    /// Exact state for host reconciliation; never exposes key bytes.
    pub fn custody_status(&self, review: TrustReview) -> Result<(Custody, bool), Error> {
        self.live()?;
        self.saved.trust.iter().find(|e| e.review == review)
            .map(|e| (e.custody, e.retired)).ok_or(Error::Denied)
    }

    /// Trusted caller must have verified the authoritative OS readback and
    /// TLS config. This is intentionally not an IPC or wire receipt.
    pub fn confirm_key_ready(&mut self, review: TrustReview, now: u64) -> Result<(), Error> {
        self.live()?;
        if self.recovering || now >= review.expires_at {
            return Err(Error::Recovery);
        }
        let mut next = self.saved.clone();
        let entry = next.trust.iter_mut().find(|e| e.review == review).ok_or(Error::Denied)?;
        if entry.retired || entry.custody != Custody::Pending
            || self.saved.revoked_peers.contains(&review.peer_pin)
            || !self.saved.routes.iter().any(|r| r.peer == review.peer_pin
                && !self.saved.revoked_routes.contains(&r.id))
        {
            return Err(Error::Denied);
        }
        entry.custody = Custody::Ready;
        self.commit(next)
    }

    /// Start an explicit one-shot deletion after retirement, positive
    /// remote absence and local grant drop. Persist intent before OS effects.
    /// Pending/Legacy may have an uncertain key; deletion is not automatic.
    pub fn begin_key_delete(&mut self, review: TrustReview) -> Result<(), Error> {
        self.live()?;
        let mut next = self.saved.clone();
        let entry = next.trust.iter_mut().find(|e| e.review == review).ok_or(Error::Denied)?;
        if !entry.retired || matches!(entry.custody, Custody::Deleting | Custody::Deleted) {
            return Err(Error::Denied);
        }
        for attempt in &self.saved.attempts {
            let data = attempt.participant.data.ok_or(Error::Corrupt)?;
            let uses_review = attempt.trust == Some(review)
                || (attempt.trust.is_none() && self.saved.routes.iter().any(|r| {
                    r.id == data.link && r.peer == review.peer_pin
                }));
            if uses_review && (attempt.absence.is_none()
                || self.registry.is_active(data.grant).map_err(Error::Session)?)
            {
                return Err(Error::Recovery);
            }
        }
        entry.custody = Custody::Deleting;
        self.commit(next)
    }

    /// Positive authoritative NotFound only; a locked/unavailable store or
    /// delete acknowledgement alone does not establish key absence.
    pub fn confirm_key_deleted(&mut self, review: TrustReview) -> Result<(), Error> {
        self.live()?;
        let mut next = self.saved.clone();
        let entry = next.trust.iter_mut().find(|e| e.review == review).ok_or(Error::Denied)?;
        if entry.retired && entry.custody == Custody::Deleted {
            return Ok(());
        }
        if !entry.retired || entry.custody != Custody::Deleting {
            return Err(Error::Denied);
        }
        entry.custody = Custody::Deleted;
        self.commit(next)
    }

    pub fn custody_inventory(&self) -> Result<Vec<(TrustReview, Custody, bool)>, Error> {
        self.live()?;
        Ok(self.saved.trust.iter().map(|e| (e.review, e.custody, e.retired)).collect())
    }

    pub fn trust_status(&self) -> Result<Vec<(TrustReview, bool)>, Error> {
        self.live()?;
        Ok(self.saved.trust.iter().map(|e| (e.review, e.retired)).collect())
    }

    /// Persist the exact attempt before releasing admission. An error after
    /// commit leaves the attempt consumed and cleanup unknown, conservatively.
    #[allow(clippy::too_many_arguments)]
    pub fn issue(
        &mut self,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
        rate: RateLimits,
        reviewed: &Observation,
        latest: &Observation,
        max_observation_age: u64,
    ) -> Result<Admission, Error> {
        self.issue_inner(request, routes, policy, selected, budget, rate, reviewed,
            latest, max_observation_age, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn issue_scoped(
        &mut self,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
        rate: RateLimits,
        reviewed: &Observation,
        latest: &Observation,
        max_observation_age: u64,
        trust: TrustReview,
    ) -> Result<Admission, Error> {
        self.issue_inner(request, routes, policy, selected, budget, rate, reviewed,
            latest, max_observation_age, Some(trust))
    }

    #[allow(clippy::too_many_arguments)]
    fn issue_inner(
        &mut self,
        request: Request,
        routes: &[Candidate],
        policy: Policy,
        selected: Candidate,
        budget: &Budget,
        rate: RateLimits,
        reviewed: &Observation,
        latest: &Observation,
        max_observation_age: u64,
        trust: Option<TrustReview>,
    ) -> Result<Admission, Error> {
        self.live()?;
        if self.recovering {
            return Err(Error::Recovery);
        }
        match trust {
            Some(review) => {
                review.validate_request(&request).map_err(Error::Transport)?;
                if !self.saved.trust.iter().any(|e| e.review == review && !e.retired && e.custody == Custody::Ready) {
                    return Err(Error::Denied);
                }
            }
            None if !self.saved.trust.is_empty() => return Err(Error::Denied),
            None => {}
        }
        let participant = request.participant;
        let data = participant.data.ok_or(Error::Invalid)?;
        if !valid_participant(participant)
            || request.binding.fence != participant.fence
            || request.binding.data != data
            || request.binding.reservation != participant.reservation
            || data.link != selected.id
            || data.route_evidence != selected.review
            || !self.saved.routes.iter().any(|r| r.matches(selected))
            || self.saved.revoked_routes.contains(&selected.id)
            || self.saved.revoked_peers.contains(&selected.peer)
        {
            return Err(Error::Denied);
        }
        if self.saved.attempts.iter().any(|a| {
            a.participant.fence == participant.fence
                || a.participant.data.is_some_and(|d| d.grant == data.grant)
        }) {
            return Err(Error::Replay);
        }
        if self.saved.attempts.len() >= MAX_ATTEMPTS {
            return Err(Error::Capacity);
        }
        let mut next = self.saved.clone();
        next.attempts.push(Attempt { participant, absence: None, trust });
        self.commit(next)?;
        let admission = self.issuer.issue_observed(
            request, routes, policy, selected, budget, &self.registry, rate,
            reviewed, latest, max_observation_age,
        ).map_err(Error::Transport)?;
        match trust {
            Some(review) => admission.with_trust_review(review).map_err(Error::Transport),
            None => Ok(admission),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::rpc_supervisor::{DataGrant, Fence, RunId};

    fn budget() -> InterfaceBudget {
        InterfaceBudget {
            interface: 2, max_sessions: 2,
            outbound_bytes_per_sec: 1000, inbound_bytes_per_sec: 1000,
        }
    }

    fn route() -> RouteReview {
        RouteReview {
            id: 1, interface: 2, peer: [1; 32],
            source: "192.168.10.1".parse().unwrap(),
            destination: "192.168.10.2".parse().unwrap(), review: [2; 32],
        }
    }

    fn participant() -> Participant {
        Participant {
            fence: Fence { run: RunId { incarnation: 1, job: 1 }, node: 1, peer_epoch: 1, generation: 1 },
            reservation: [3; 32], expires_at: 100,
            data: Some(DataGrant { link: 1, route_evidence: [2; 32], grant: [4; 32], isolation_review: [5; 32] }),
        }
    }

    fn absence(p: Participant) -> Absence {
        Absence {
            fence: p.fence, reservation: p.reservation, data: p.data,
            process_absence: [6; 32], data_closed: Some([7; 32]), reservation_release: [8; 32],
        }
    }

    fn private_dir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn offline_inspection_is_read_only_and_refuses_live_owner() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        ledger.revoke_route(1).unwrap();
        assert!(inspect(root.path()).is_err());
        drop(ledger);
        let before = fs::read(root.path().join(STATE)).unwrap();
        let summary = inspect(root.path()).unwrap();
        assert_eq!(summary.routes, 1);
        assert_eq!(summary.revoked_routes, 1);
        assert_eq!(summary.pending_cleanup, 0);
        assert_eq!(summary.interface, 2);
        assert_eq!(fs::read(root.path().join(STATE)).unwrap(), before);
        assert_eq!(inspect(root.path()).unwrap(), summary);
    }

    #[test]
    fn exclusive_lease_and_revocations_survive_restart() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        assert!(Ledger::recover(root.path()).is_err());
        assert_eq!(ledger.revoke_route(1).unwrap(), 0);
        assert_eq!(ledger.revoke_peer([1; 32]).unwrap(), 0);
        drop(ledger);
        let mut ledger = Ledger::recover(root.path()).unwrap();
        assert!(ledger.recovering);
        assert_eq!(ledger.saved.revoked_routes, vec![1]);
        assert_eq!(ledger.saved.revoked_peers, vec![[1; 32]]);
        ledger.enable_after_recovery().unwrap();
        assert!(!ledger.recovering);
    }

    #[test]
    fn unresolved_attempt_requires_exact_absence_and_remains_consumed() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        let p = participant();
        let mut next = ledger.saved.clone();
        next.attempts.push(Attempt { participant: p, absence: None, trust: None });
        ledger.commit(next).unwrap();
        drop(ledger);
        let mut ledger = Ledger::recover(root.path()).unwrap();
        assert_eq!(ledger.pending_cleanup().unwrap(), vec![p]);
        assert!(matches!(ledger.observe_local_grant_closed(p), Err(Error::Recovery)));
        assert!(matches!(ledger.enable_after_recovery(), Err(Error::Recovery)));
        let mut wrong = absence(p);
        wrong.data_closed = None;
        assert!(matches!(ledger.confirm_absence(wrong), Err(Error::Invalid)));
        ledger.confirm_absence(absence(p)).unwrap();
        ledger.confirm_absence(absence(p)).unwrap();
        ledger.enable_after_recovery().unwrap();
        drop(ledger);
        let ledger = Ledger::recover(root.path()).unwrap();
        assert!(ledger.pending_cleanup().unwrap().is_empty());
        assert_eq!(ledger.saved.attempts[0].participant, p);
    }

    #[test]
    fn exact_absence_waits_for_revoked_local_grant_to_drop() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        let p = participant();
        let mut next = ledger.saved.clone();
        next.attempts.push(Attempt { participant: p, absence: None, trust: None });
        ledger.commit(next).unwrap();
        let reviewed = route();
        let candidate = Candidate {
            id: reviewed.id,
            interface: reviewed.interface,
            peer: reviewed.peer,
            source: reviewed.source,
            destination: reviewed.destination,
            profile: crate::rpc_route_policy::Profile::Lan,
            review: reviewed.review,
            measurement: [9; 32],
            observed_at: 1,
            expires_at: 100,
            outbound_bps: 1000,
            inbound_bps: 1000,
            rtt_micros: 10,
            link_up: true,
            revoked: false,
        };
        let (lease, mut cancelled) = ledger.registry.reserve(
            candidate,
            p.data.unwrap().grant,
            crate::rpc_relay::Limits {
                local_to_tunnel: 100,
                tunnel_to_local: 100,
                buffer_bytes: 1,
                idle_ms: 1000,
                duration_ms: 2000,
            },
            RateLimits { local_to_tunnel_bps: 100, tunnel_to_local_bps: 100 },
        ).unwrap();
        let receipt = absence(p);
        assert!(matches!(ledger.confirm_absence(receipt), Err(Error::Recovery)));
        assert!(matches!(ledger.observe_local_grant_closed(p), Ok(None)));
        assert_eq!(cancelled.try_recv(), Ok(()));
        assert_eq!(ledger.pending_cleanup().unwrap(), vec![p]);
        assert_eq!(ledger.local_usage().unwrap().sessions, 1);
        assert!(matches!(ledger.confirm_absence(receipt), Err(Error::Recovery)));
        drop(lease);
        let observed = ledger.observe_local_grant_closed(p).unwrap().unwrap();
        assert_eq!(observed.participant(), p);
        assert_ne!(observed.evidence(), [0; 32]);
        assert_eq!(ledger.pending_cleanup().unwrap(), vec![p]);
        assert!(matches!(ledger.observe_local_grant_closed(Participant {
            reservation: [99; 32], ..p
        }), Err(Error::Denied)));
        ledger.confirm_absence(receipt).unwrap();
        ledger.confirm_absence(receipt).unwrap();
        assert!(ledger.pending_cleanup().unwrap().is_empty());
        assert_eq!(ledger.local_usage().unwrap().sessions, 0);
        let mut conflicting = receipt;
        conflicting.process_absence = [10; 32];
        assert!(matches!(ledger.confirm_absence(conflicting), Err(Error::Invalid)));
    }

    #[test]
    fn corrupt_state_cannot_reopen() {
        let root = private_dir();
        drop(Ledger::begin(root.path(), budget(), vec![route()]).unwrap());
        fs::write(root.path().join(STATE), b"{}").unwrap();
        assert!(matches!(Ledger::recover(root.path()), Err(Error::Corrupt)));
    }

    #[test]
    fn duplicate_fence_or_grant_is_invalid_on_disk() {
        let root = private_dir();
        let ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        let mut next = ledger.saved.clone();
        let p = participant();
        next.attempts.push(Attempt { participant: p, absence: None, trust: None });
        next.attempts.push(Attempt { participant: p, absence: None, trust: None });
        assert!(matches!(validate(&next), Err(Error::Corrupt)));
    }

    #[test]
    fn failed_write_quarantines_admission() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        fs::remove_file(root.path().join(STATE)).unwrap();
        assert!(ledger.revoke_route(1).is_err());
        assert!(matches!(ledger.pending_cleanup(), Err(Error::Quarantined)));
    }

    fn rotated() -> RouteReview {
        RouteReview { id: 2, review: [9; 32], ..route() }
    }

    #[test]
    fn rotation_requires_revocation_and_cleanup_and_preserves_history() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        assert!(matches!(ledger.rotate_route(1, rotated()), Err(Error::Denied)));
        let p = participant();
        let mut next = ledger.saved.clone();
        next.attempts.push(Attempt { participant: p, absence: None, trust: None });
        ledger.commit(next).unwrap();
        ledger.revoke_route(1).unwrap();
        assert!(matches!(ledger.rotate_route(1, rotated()), Err(Error::Recovery)));
        ledger.confirm_absence(absence(p)).unwrap();
        ledger.rotate_route(1, rotated()).unwrap();
        assert!(matches!(ledger.rotate_route(1, rotated()), Err(Error::Denied)));
        drop(ledger);
        let ledger = Ledger::recover(root.path()).unwrap();
        assert_eq!(ledger.saved.routes, vec![route(), rotated()]);
        assert_eq!(ledger.saved.revoked_routes, vec![1]);
        assert_eq!(ledger.saved.attempts[0].participant, p);
    }

    #[test]
    fn rotation_cannot_lift_peer_revocation_or_change_peer() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        ledger.revoke_route(1).unwrap();
        let other_peer = RouteReview { peer: [10; 32], ..rotated() };
        assert!(matches!(ledger.rotate_route(1, other_peer), Err(Error::Denied)));
        ledger.revoke_peer(route().peer).unwrap();
        assert!(matches!(ledger.rotate_route(1, rotated()), Err(Error::Denied)));
    }

    #[test]
    fn relay_report_is_bound_to_attempt_and_never_proves_absence() {
        use crate::rpc_relay::{Direction, Side};
        use crate::rpc_supervisor::{NodeView, Phase};
        let p = participant();
        let view = View {
            id: p.fence.run, phase: Phase::Running, end: None, now: 1,
            nodes: vec![NodeView {
                participant: p, state: NodeState::Ready, last_pulse: 1,
                sequence: 1, ready_evidence: Some([1; 32]), absence: None,
            }],
            placement_evidence: None, completion_evidence: None,
        };
        let mut report = Report {
            fence: p.fence, link: 1, channel_evidence: [8; 32], side: Side::Worker,
            local_to_tunnel: Direction::default(), tunnel_to_local: Direction::default(),
            elapsed_ms: 1, end: RelayEnd::Complete,
        };
        assert!(report_event(&view, p, &report).unwrap().is_none());
        report.end = RelayEnd::Revoked;
        assert!(matches!(report_event(&view, p, &report), Ok(Some(Event::Revoked(f))) if f == p.fence));
        report.end = RelayEnd::Idle;
        assert!(matches!(report_event(&view, p, &report), Ok(Some(Event::Disconnected(f))) if f == p.fence));
        report.link = 2;
        assert!(matches!(report_event(&view, p, &report), Err(Error::Denied)));
    }

    fn trust(generation: u64) -> TrustReview {
        TrustReview {
            evidence: [generation as u8; 32], generation, ca_set: [21; 32],
            local_pin: [22; 32], peer_pin: route().peer,
            side: crate::rpc_relay::Side::Coordinator, peer_epoch: 1, expires_at: 100,
        }
    }

    #[test]
    fn trust_retirement_and_generation_survive_restart() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        ledger.register_trust(trust(1), 1).unwrap();
        assert!(matches!(ledger.register_trust(trust(2), 1), Err(Error::Denied)));
        ledger.retire_trust(trust(1).evidence, 1).unwrap();
        ledger.register_trust(trust(2), 1).unwrap();
        drop(ledger);
        let mut ledger = Ledger::recover(root.path()).unwrap();
        assert_eq!(ledger.trust_status().unwrap(), vec![(trust(1), true), (trust(2), true)]);
        ledger.enable_after_recovery().unwrap();
        assert!(matches!(ledger.register_trust(trust(2), 1), Err(Error::Denied)));
        ledger.register_trust(trust(3), 1).unwrap();
    }

    #[test]
    fn trust_rotation_requires_prior_absence() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        ledger.register_trust(trust(1), 1).unwrap();
        let p = participant();
        let mut next = ledger.saved.clone();
        next.attempts.push(Attempt { participant: p, absence: None, trust: Some(trust(1)) });
        ledger.commit(next).unwrap();
        ledger.retire_trust(trust(1).evidence, 1).unwrap();
        assert!(matches!(ledger.register_trust(trust(2), 1), Err(Error::Recovery)));
        ledger.confirm_absence(absence(p)).unwrap();
        ledger.register_trust(trust(2), 1).unwrap();
    }

    #[test]
    fn expired_review_and_revoked_peer_are_denied() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        assert!(matches!(ledger.register_trust(trust(1), 100), Err(Error::Denied)));
        ledger.revoke_peer(route().peer).unwrap();
        assert!(matches!(ledger.register_trust(trust(1), 1), Err(Error::Denied)));
    }

    #[test]
    fn custody_requires_pending_then_ready_and_never_reactivates_after_restart() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        let review = trust(1);
        ledger.register_trust(review, 1).unwrap();
        assert_eq!(ledger.custody_status(review).unwrap(), (Custody::Pending, false));
        ledger.confirm_key_ready(review, 2).unwrap();
        assert_eq!(ledger.custody_status(review).unwrap(), (Custody::Ready, false));
        assert!(ledger.confirm_key_ready(review, 2).is_err());
        assert!(ledger.begin_key_delete(review).is_err());
        drop(ledger);
        let mut ledger = Ledger::recover(root.path()).unwrap();
        assert_eq!(ledger.custody_status(review).unwrap(), (Custody::Ready, true));
        assert!(ledger.confirm_key_ready(review, 2).is_err());
        ledger.begin_key_delete(review).unwrap();
        drop(ledger);
        let mut ledger = Ledger::recover(root.path()).unwrap();
        assert_eq!(ledger.custody_status(review).unwrap(), (Custody::Deleting, true));
        assert!(ledger.begin_key_delete(review).is_err());
        ledger.confirm_key_deleted(review).unwrap();
        ledger.confirm_key_deleted(review).unwrap();
        assert_eq!(ledger.custody_status(review).unwrap(), (Custody::Deleted, true));
    }

    #[test]
    fn key_delete_blocks_until_exact_attempt_cleanup() {
        let root = private_dir();
        let mut ledger = Ledger::begin(root.path(), budget(), vec![route()]).unwrap();
        let review = trust(1);
        ledger.register_trust(review, 1).unwrap();
        ledger.confirm_key_ready(review, 2).unwrap();
        let p = participant();
        let mut next = ledger.saved.clone();
        next.attempts.push(Attempt { participant: p, absence: None, trust: Some(review) });
        ledger.commit(next).unwrap();
        ledger.retire_trust(review.evidence, review.generation).unwrap();
        assert!(matches!(ledger.begin_key_delete(review), Err(Error::Recovery)));
        assert!(ledger.confirm_key_deleted(review).is_err());
        ledger.confirm_absence(absence(p)).unwrap();
        ledger.begin_key_delete(review).unwrap();
        ledger.confirm_key_deleted(review).unwrap();
    }
}
