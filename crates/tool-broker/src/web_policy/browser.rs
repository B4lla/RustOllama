//! F11a/b browser host lifecycle and navigation history. This does not
//! instantiate WebView2, sandbox it, intercept requests or grant egress.
//! No privileged IPC, downloads, uploads, credentials or scripting surface.
pub mod artifact;
pub mod local_view;
pub mod reviewed;
use super::RemotePolicy;
use crate::Scope;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};
pub type Hash = [u8; 32];
const MAX_TABS: usize = 16;
const MAX_HISTORY: usize = 64;
const MAX_SESSIONS: usize = 4096;
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Denied,
    State,
    Stale,
    Evidence,
    Limit,
    Clock,
}
fn valid(h: Hash) -> bool {
    h != [0; 32]
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Human,
    Agent,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub scope: Scope,
    pub process: Hash,
    pub port: u16,
    pub revision: Hash,
    pub evidence: Hash,
    pub expires_ms: u64,
    /// Trusted supervisor verified exact workspace process/listener and
    /// loopback-only binding. This is not established by a port number.
    pub isolated_loopback: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Remote,
    Local(Preview),
    Artifact(artifact::Binding),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub scope: Scope,
    pub profile: Hash,
    pub audience: Audience,
    pub mode: Mode,
    pub policy_revision: Hash,
    pub evidence: Hash,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tab {
    pub pool: u64,
    pub id: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub tab: Tab,
    pub review: Open,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub launch: Launch,
    pub host: Hash,
    pub evidence: Hash,
    /// Host independently verified isolated profile, no privileged IPC,
    /// no inherited credentials, disabled unsafe permissions and actual
    /// egress enforcement. Do not claim WebView2 provides this by default.
    pub isolation_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    New,
    Back,
    Forward,
    Refresh,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigation {
    pub tab: Tab,
    pub sequence: u64,
    pub host: Hash,
    pub url: String,
    pub movement: Move,
    pub policy_revision: Hash,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub navigation: Navigation,
    pub final_url: String,
    pub evidence: Hash,
    /// Exact permitted target, enforced subresource policy and no redirects
    /// outside reviewed scope. This contract intentionally rejects changed
    /// final URL; a redirect must be a separate reviewed navigation.
    pub target_and_egress_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Ready,
    Navigating,
    Stopping,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub tab: Tab,
    pub phase: Phase,
    pub current: Option<String>,
    pub back: bool,
    pub forward: bool,
}
struct Entry {
    launch: Launch,
    phase: Phase,
    host: Option<Hash>,
    history: Vec<String>,
    cursor: Option<usize>,
    sequence: u64,
    pending: Option<Navigation>,
    last_evidence: Hash,
}
pub struct Pool {
    scope: Scope,
    instance: u64,
    now: u64,
    next: u64,
    entries: BTreeMap<Tab, Entry>,
    profiles: BTreeSet<Hash>,
    hosts: BTreeSet<Hash>,
    artifact_origins: BTreeSet<Hash>,
    next_artifact_review: u64,
}
impl Pool {
    pub fn new(scope: Scope, now: u64) -> Result<Self, Error> {
        if scope.conversation.is_none() {
            return Err(Error::Scope);
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            scope,
            instance,
            now,
            next: 0,
            entries: BTreeMap::new(),
            profiles: BTreeSet::new(),
            hosts: BTreeSet::new(),
            artifact_origins: BTreeSet::new(),
            next_artifact_review: 0,
        })
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        for e in self.entries.values_mut() {
            let expired = now >= e.launch.review.expires_ms
                || matches!(&e.launch.review.mode,Mode::Local(p) if now>=p.expires_ms);
            if expired && e.phase != Phase::Stopping {
                e.phase = Phase::Unknown;
            }
        }
        Ok(())
    }
    pub fn open(&mut self, now: u64, review: Open, confirmed: bool) -> Result<Launch, Error> {
        self.advance(now)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        if review.scope != self.scope {
            return Err(Error::Scope);
        }
        if ![review.profile, review.policy_revision, review.evidence]
            .into_iter()
            .all(valid)
            || review.expires_ms <= now
            || review.expires_ms - now > 3_600_000
        {
            return Err(Error::Invalid);
        }
        if let Mode::Local(p) = &review.mode {
            if p.scope != self.scope
                || !p.isolated_loopback
                || p.port == 0
                || p.expires_ms <= now
                || ![p.process, p.revision, p.evidence].into_iter().all(valid)
            {
                return Err(Error::Denied);
            }
        }
        if matches!(&review.mode, Mode::Artifact(_)) {
            return Err(Error::Denied);
        }
        self.open_reviewed(review)
    }
    fn open_reviewed(&mut self, review: Open) -> Result<Launch, Error> {
        // Separate profiles for every tab and audience; no sharing of
        // human cookies with agent or preview. Host enforces on disk.
        if self.profiles.contains(&review.profile) {
            return Err(Error::Denied);
        }
        if self.entries.len() >= MAX_TABS || self.profiles.len() >= MAX_SESSIONS {
            return Err(Error::Limit);
        }
        self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        let tab = Tab {
            pool: self.instance,
            id: self.next,
        };
        self.profiles.insert(review.profile);
        let launch = Launch { tab, review };
        self.entries.insert(
            tab,
            Entry {
                launch: launch.clone(),
                phase: Phase::Starting,
                host: None,
                history: Vec::new(),
                cursor: None,
                sequence: 0,
                pending: None,
                last_evidence: launch.review.evidence,
            },
        );
        Ok(launch)
    }
    pub fn ready(&mut self, now: u64, r: Ready) -> Result<(), Error> {
        self.advance(now)?;
        if matches!(&r.launch.review.mode, Mode::Artifact(_)) {
            return Err(Error::Denied);
        }
        self.ready_reviewed(r)
    }
    fn ready_reviewed(&mut self, r: Ready) -> Result<(), Error> {
        let reused = self.hosts.contains(&r.host);
        let e = self.entries.get_mut(&r.launch.tab).ok_or(Error::Stale)?;
        if e.launch != r.launch || e.phase != Phase::Starting {
            return Err(Error::Stale);
        }
        if reused
            || !r.isolation_verified
            || !valid(r.host)
            || !valid(r.evidence)
            || r.evidence == e.last_evidence
        {
            e.phase = Phase::Unknown;
            return Err(Error::Evidence);
        }
        self.hosts.insert(r.host);
        e.host = Some(r.host);
        e.phase = Phase::Ready;
        e.last_evidence = r.evidence;
        Ok(())
    }
    fn target(
        scope: &Scope,
        e: &Entry,
        url: &str,
        remote: &RemotePolicy,
        preview: Option<&Preview>,
        now: u64,
    ) -> Result<(), Error> {
        match &e.launch.review.mode {
            Mode::Artifact(_) => Err(Error::Denied),
            Mode::Remote => remote
                .check_target(scope, url, 0)
                .map(|_| ())
                .map_err(|_| Error::Denied),
            Mode::Local(p) => {
                if &p.scope != scope
                    || preview != Some(p)
                    || !p.isolated_loopback
                    || now >= p.expires_ms
                {
                    return Err(Error::Denied);
                }
                // Exact registered literal IPv4 loopback origin. No arbitrary
                // LAN, file scheme, credentials, proxy or alternate host.
                let origin = format!("http://127.0.0.1:{}/", p.port);
                let path = url.strip_prefix(&origin).ok_or(Error::Denied)?;
                if url.len() > 4096
                    || path.starts_with('/')
                    || path
                        .split('?')
                        .next()
                        .is_some_and(|p| p.split('/').any(|s| matches!(s, "." | "..")))
                    || !path
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/-._~?&=+".contains(&b))
                {
                    return Err(Error::Denied);
                }
                Ok(())
            }
        }
    }
    /// Navigation is an intent, not a network grant. Back/forward/refresh
    /// recheck the same live policy, never resurrect a revoked origin.
    #[allow(clippy::too_many_arguments)]
    pub fn navigate(
        &mut self,
        now: u64,
        tab: Tab,
        movement: Move,
        url: Option<&str>,
        remote: &RemotePolicy,
        preview: Option<&Preview>,
        policy_revision: Hash,
        confirmed: bool,
    ) -> Result<Navigation, Error> {
        self.advance(now)?;
        if !confirmed {
            return Err(Error::Denied);
        }
        let e = self.entries.get_mut(&tab).ok_or(Error::Stale)?;
        if e.phase != Phase::Ready {
            return Err(Error::State);
        }
        if e.launch.review.policy_revision != policy_revision {
            e.phase = Phase::Unknown;
            return Err(Error::Stale);
        }
        let target = match movement {
            Move::New => url.ok_or(Error::Invalid)?.to_owned(),
            Move::Back if url.is_none() => e
                .cursor
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| e.history.get(i))
                .ok_or(Error::State)?
                .clone(),
            Move::Forward if url.is_none() => e
                .cursor
                .and_then(|i| e.history.get(i + 1))
                .ok_or(Error::State)?
                .clone(),
            Move::Refresh if url.is_none() => e
                .cursor
                .and_then(|i| e.history.get(i))
                .ok_or(Error::State)?
                .clone(),
            _ => return Err(Error::Invalid),
        };
        Self::target(&self.scope, e, &target, remote, preview, now)?;
        e.sequence = e.sequence.checked_add(1).ok_or(Error::Limit)?;
        let n = Navigation {
            tab,
            sequence: e.sequence,
            host: e.host.ok_or(Error::State)?,
            url: target,
            movement,
            policy_revision,
        };
        e.pending = Some(n.clone());
        e.phase = Phase::Navigating;
        Ok(n)
    }
    /// Recheck live authority while a host is active. A policy change
    /// requests quarantine; the adapter must physically stop traffic.
    pub fn revalidate(
        &mut self,
        now: u64,
        tab: Tab,
        remote: &RemotePolicy,
        preview: Option<&Preview>,
        policy_revision: Hash,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let e = self.entries.get_mut(&tab).ok_or(Error::Stale)?;
        if !matches!(e.phase, Phase::Ready | Phase::Navigating) {
            return Err(Error::State);
        }
        let target = e
            .pending
            .as_ref()
            .map(|p| p.url.as_str())
            .or_else(|| e.cursor.and_then(|i| e.history.get(i)).map(String::as_str));
        let mode_valid = match &e.launch.review.mode {
            Mode::Artifact(_) => false,
            Mode::Remote => remote.enabled && remote.scope == self.scope,
            Mode::Local(p) => preview == Some(p) && p.isolated_loopback && now < p.expires_ms,
        };
        if !mode_valid
            || policy_revision != e.launch.review.policy_revision
            || target
                .is_some_and(|url| Self::target(&self.scope, e, url, remote, preview, now).is_err())
        {
            e.phase = Phase::Unknown;
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn loaded(
        &mut self,
        now: u64,
        r: Loaded,
        remote: &RemotePolicy,
        preview: Option<&Preview>,
        policy_revision: Hash,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let e = self
            .entries
            .get_mut(&r.navigation.tab)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Navigating || e.pending.as_ref() != Some(&r.navigation) {
            return Err(Error::Stale);
        }
        if !r.target_and_egress_verified
            || !valid(r.evidence)
            || r.evidence == e.last_evidence
            || r.final_url != r.navigation.url
            || policy_revision != e.launch.review.policy_revision
            || Self::target(&self.scope, e, &r.final_url, remote, preview, now).is_err()
        {
            e.phase = Phase::Unknown;
            return Err(Error::Evidence);
        }
        match r.navigation.movement {
            Move::New => {
                e.history.truncate(e.cursor.map_or(0, |i| i + 1));
                if e.history.len() == MAX_HISTORY {
                    e.history.remove(0);
                }
                e.history.push(r.final_url);
                e.cursor = Some(e.history.len() - 1);
            }
            Move::Back => e.cursor = e.cursor.and_then(|i| i.checked_sub(1)),
            Move::Forward => e.cursor = e.cursor.map(|i| i + 1),
            Move::Refresh => {}
        }
        e.pending = None;
        e.phase = Phase::Ready;
        e.last_evidence = r.evidence;
        Ok(())
    }
    pub fn views(&self) -> Vec<View> {
        self.entries
            .iter()
            .map(|(tab, e)| View {
                tab: *tab,
                phase: e.phase,
                current: e.cursor.and_then(|i| e.history.get(i)).cloned(),
                back: e.cursor.is_some_and(|i| i > 0),
                forward: e.cursor.is_some_and(|i| i + 1 < e.history.len()),
            })
            .collect()
    }
    /// Revoke all active tabs on policy change. No physical close here.
    pub fn revoke(&mut self) -> Vec<Tab> {
        for e in self.entries.values_mut() {
            if e.phase != Phase::Stopping {
                e.phase = Phase::Unknown;
            }
        }
        self.entries.keys().copied().collect()
    }
    pub fn close(&mut self, tab: Tab) -> Result<Launch, Error> {
        let e = self.entries.get_mut(&tab).ok_or(Error::Stale)?;
        if e.phase == Phase::Stopping {
            return Err(Error::State);
        }
        e.phase = Phase::Stopping;
        Ok(e.launch.clone())
    }
    /// No tab/profile slot is freed until trusted evidence establishes
    /// actual host/controller/descendant exit, profile cleanup and no
    /// in-flight navigation. Closing a window alone does not prove this.
    pub fn exited(
        &mut self,
        launch: &Launch,
        evidence: Hash,
        resources_released: bool,
    ) -> Result<(), Error> {
        let e = self.entries.get(&launch.tab).ok_or(Error::Stale)?;
        if matches!(&e.launch.review.mode, Mode::Artifact(_)) {
            return Err(Error::Denied);
        }
        self.exit_reviewed(launch, evidence, resources_released)
    }
    fn exit_reviewed(
        &mut self,
        launch: &Launch,
        evidence: Hash,
        resources_released: bool,
    ) -> Result<(), Error> {
        let e = self.entries.get(&launch.tab).ok_or(Error::Stale)?;
        if &e.launch != launch || !matches!(e.phase, Phase::Stopping | Phase::Unknown) {
            return Err(Error::State);
        }
        if !resources_released || !valid(evidence) || evidence == e.last_evidence {
            return Err(Error::Evidence);
        }
        self.entries.remove(&launch.tab);
        Ok(())
    }
}
