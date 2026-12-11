//! F11c: generated artifact preview lifecycle, sharing the existing Pool.
//! This is an offline contract, NOT an HTML sandbox, browser or IPC server.
//! Host must verify identity, content, process and actual isolation.
pub mod controls;
pub mod export;
use super::{Audience, Error, Hash, Launch, Mode, Open, Phase, Pool, Ready, valid};
use crate::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_FILES: usize = 64;
const MAX_FILE: usize = 512 * 1024;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_TTL: u64 = 900_000;
const MAX_IDLE: u64 = 60_000;
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(super) fn path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && !p.ends_with('.')
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && !matches!(
                    p.split('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                )
        })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Markdown,
    Code,
    Html,
    Css,
    JavaScript,
}
impl Kind {
    fn suffix(self) -> &'static str {
        match self {
            Self::Text => ".txt",
            Self::Markdown => ".md",
            Self::Code => ".code",
            Self::Html => ".html",
            Self::Css => ".css",
            Self::JavaScript => ".js",
        }
    }
    fn tag(self) -> u8 {
        match self {
            Self::Text => 0,
            Self::Markdown => 1,
            Self::Code => 2,
            Self::Html => 3,
            Self::Css => 4,
            Self::JavaScript => 5,
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            Self::Text | Self::Markdown | Self::Code => "text/plain; charset=utf-8",
            Self::Html => "text/html; charset=utf-8",
            Self::Css => "text/css; charset=utf-8",
            Self::JavaScript => "text/javascript; charset=utf-8",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub kind: Kind,
    pub digest: Hash,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub entry: String,
    pub files: Vec<File>,
}
impl Manifest {
    pub fn fingerprint(&self) -> Result<Hash, Error> {
        if self.files.is_empty() || self.files.len() > MAX_FILES || !path(&self.entry) {
            return Err(Error::Limit);
        }
        let mut names = BTreeSet::new();
        let mut prefixes = std::collections::BTreeMap::new();
        let mut total = 0u64;
        let mut previous = None;
        for f in &self.files {
            if !path(&f.path)
                || !f.path.ends_with(f.kind.suffix())
                || !valid(f.digest)
                || f.bytes == 0
                || f.bytes > MAX_FILE as u64
                || previous.is_some_and(|p: &str| p >= f.path.as_str())
                || !names.insert(f.path.to_ascii_lowercase())
            {
                return Err(Error::Invalid);
            }
            for prefix in f.path.match_indices('/').map(|(i, _)| &f.path[..i]) {
                if prefixes
                    .insert(prefix.to_ascii_lowercase(), prefix)
                    .is_some_and(|old| old != prefix)
                {
                    return Err(Error::Invalid);
                }
            }
            previous = Some(f.path.as_str());
            total = total.checked_add(f.bytes).ok_or(Error::Limit)?;
        }
        if total > MAX_BYTES as u64 {
            return Err(Error::Limit);
        }
        for n in &names {
            if n.match_indices('/').any(|(i, _)| names.contains(&n[..i])) {
                return Err(Error::Invalid);
            }
        }
        let entry = self
            .files
            .iter()
            .find(|f| f.path == self.entry)
            .ok_or(Error::Invalid)?;
        if entry.kind != Kind::Html
            || self
                .files
                .iter()
                .any(|f| !matches!(f.kind, Kind::Html | Kind::Css | Kind::JavaScript))
            || self.files.iter().filter(|f| f.kind == Kind::Html).count() != 1
        {
            return Err(Error::Denied);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-artifact-manifest-v1");
        field(&mut h, self.entry.as_bytes());
        for f in &self.files {
            field(&mut h, f.path.as_bytes());
            field(&mut h, &[f.kind.tag()]);
            field(&mut h, &f.digest);
            field(&mut h, &f.bytes.to_be_bytes());
        }
        Ok(h.finalize().into())
    }
}
/// Inert previews are UTF-8 data only, not Markdown links or syntax
/// evaluation. Host renders this as text, never uses browser MIME sniffing.
pub fn inert_text(kind: Kind, bytes: &[u8], expected: Hash) -> Result<&str, Error> {
    if !matches!(kind, Kind::Text | Kind::Markdown | Kind::Code)
        || bytes.len() > MAX_FILE
        || hash(bytes) != expected
    {
        return Err(Error::Denied);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid);
    }
    Ok(text)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub artifact: String,
    pub revision: Hash,
    pub manifest: Hash,
    pub origin: Hash,
    pub idle_ms: u64,
}
impl Binding {
    fn check(&self) -> Result<(), Error> {
        if !id(&self.artifact)
            || ![self.revision, self.manifest, self.origin]
                .into_iter()
                .all(valid)
            || !(1..=MAX_IDLE).contains(&self.idle_ms)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub scope: Scope,
    pub profile: Hash,
    pub policy_revision: Hash,
    pub binding: Binding,
    pub manifest: Manifest,
    pub evidence: Hash,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub review: Review,
    pub request: Request,
    pub pool: u64,
    pub id: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub host: Hash,
    pub origin: Hash,
    pub manifest: Hash,
    pub evidence: Hash,
    pub offline_all_channels: bool,
    pub no_privileged_ipc: bool,
    pub ephemeral_storage: bool,
    pub no_os_or_profile_access: bool,
    pub no_permissions_or_popups: bool,
    pub resource_limits_enforced: bool,
}
impl Isolation {
    fn matches(&self, b: &Binding) -> bool {
        valid(self.host)
            && valid(self.evidence)
            && self.origin == b.origin
            && self.manifest == b.manifest
            && self.offline_all_channels
            && self.no_privileged_ipc
            && self.ephemeral_storage
            && self.no_os_or_profile_access
            && self.no_permissions_or_popups
            && self.resource_limits_enforced
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub launch: Launch,
    pub intent: Intent,
    pub approval_expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub start: Start,
    pub isolation: Isolation,
    pub policy_revision: Hash,
    pub evidence: Hash,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub artifact_current: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub start: Start,
    pub path: String,
    pub digest: Hash,
    pub bytes: u64,
    pub mime: &'static str,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub start: Start,
    pub host: Option<Hash>,
    pub evidence: Hash,
    pub process_tree_absent: bool,
    pub profile_destroyed: bool,
    pub no_requests_in_flight: bool,
}
/// Sidecar borrows the same browser Pool for all effects; it cannot start
/// an independent host or exceed the pool's tab/profile budget.
struct Active {
    start: Start,
    live: Option<Live>,
    last_activity: u64,
    requests: u32,
    served_bytes: u64,
}
pub struct Gate {
    pending: Option<Intent>,
    active: std::collections::BTreeMap<super::Tab, Active>,
    evidence: BTreeSet<Hash>,
    now: u64,
    pool: Option<u64>,
}
impl Gate {
    pub fn new(now: u64) -> Self {
        Self {
            pending: None,
            active: std::collections::BTreeMap::new(),
            evidence: BTreeSet::new(),
            now,
            pool: None,
        }
    }
    fn clock(&mut self, pool: &mut Pool, now: u64) -> Result<(), Error> {
        if now < self.now || self.pool.is_some_and(|p| p != pool.instance) {
            return Err(Error::Stale);
        }
        pool.advance(now)?;
        self.now = now;
        self.pool = Some(pool.instance);
        Ok(())
    }
    fn fresh(&self, h: Hash) -> Result<(), Error> {
        if !valid(h) || self.evidence.contains(&h) {
            return Err(Error::Evidence);
        }
        if self.evidence.len() >= 4096 {
            return Err(Error::Limit);
        }
        Ok(())
    }
    fn quarantine(pool: &mut Pool, tab: super::Tab) {
        if let Some(e) = pool.entries.get_mut(&tab) {
            if e.phase != Phase::Stopping {
                e.phase = Phase::Unknown;
            }
        }
    }
    fn check_review(r: &Review, pool: &Pool, now: u64) -> Result<(), Error> {
        if r.scope != pool.scope {
            return Err(Error::Scope);
        }
        r.binding.check()?;
        if r.manifest.fingerprint()? != r.binding.manifest
            || !valid(r.profile)
            || !valid(r.policy_revision)
            || !valid(r.evidence)
            || r.expires_ms <= now
            || r.expires_ms - now > MAX_TTL
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn review(&mut self, pool: &mut Pool, now: u64, r: Review) -> Result<Intent, Error> {
        self.clock(pool, now)?;
        Self::check_review(&r, pool, now)?;
        if self.pending.is_some() {
            return Err(Error::State);
        }
        if pool.artifact_origins.contains(&r.binding.origin) {
            return Err(Error::Denied);
        }
        if pool.artifact_origins.len() >= 4096 {
            return Err(Error::Limit);
        }
        self.fresh(r.evidence)?;
        pool.next_artifact_review = pool
            .next_artifact_review
            .checked_add(1)
            .ok_or(Error::Limit)?;
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-artifact-open-v1");
        field(&mut h, &pool.instance.to_be_bytes());
        field(&mut h, &pool.next_artifact_review.to_be_bytes());
        field(&mut h, r.scope.owner.as_str().as_bytes());
        field(&mut h, r.scope.workspace.as_str().as_bytes());
        field(
            &mut h,
            r.scope
                .project
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(
            &mut h,
            r.scope
                .conversation
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(&mut h, r.binding.artifact.as_bytes());
        for b in [
            r.profile,
            r.policy_revision,
            r.binding.revision,
            r.binding.manifest,
            r.binding.origin,
            r.evidence,
        ] {
            field(&mut h, &b);
        }
        field(&mut h, &r.binding.idle_ms.to_be_bytes());
        field(&mut h, &r.expires_ms.to_be_bytes());
        let request = Request {
            scope: r.scope.clone(),
            action: Action::Execute,
            fingerprint: h.finalize().into(),
        };
        let intent = Intent {
            review: r,
            request,
            pool: pool.instance,
            id: pool.next_artifact_review,
        };
        self.pending = Some(intent.clone());
        Ok(intent)
    }
    pub fn cancel_review(&mut self, intent: &Intent) -> Result<(), Error> {
        if self.pending.as_ref() != Some(intent) {
            return Err(Error::Stale);
        }
        self.pending = None;
        Ok(())
    }
    pub fn open(
        &mut self,
        pool: &mut Pool,
        now: u64,
        intent: Intent,
        policy: &Policy,
        approval: Approval,
    ) -> Result<Start, Error> {
        self.clock(pool, now)?;
        if self.pending.as_ref() != Some(&intent) {
            return Err(Error::Stale);
        }
        self.pending = None;
        Self::check_review(&intent.review, pool, now)?;
        if policy.decide(&intent.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        let expiry = approval.expires_ms.min(intent.review.expires_ms);
        let token = policy
            .authorize(&intent.request, Some(approval), now)
            .map_err(|_| Error::Denied)?;
        if !token.matches(&intent.request, now) {
            return Err(Error::Denied);
        }
        let r = &intent.review;
        self.fresh(r.evidence)?;
        if pool.artifact_origins.contains(&r.binding.origin) {
            return Err(Error::Denied);
        }
        let launch = pool.open_reviewed(Open {
            scope: r.scope.clone(),
            profile: r.profile,
            audience: Audience::Human,
            mode: Mode::Artifact(r.binding.clone()),
            policy_revision: r.policy_revision,
            evidence: r.evidence,
            expires_ms: expiry,
        })?;
        let start = Start {
            launch,
            intent,
            approval_expires_ms: expiry,
        };
        pool.artifact_origins
            .insert(start.intent.review.binding.origin);
        self.evidence.insert(start.intent.review.evidence);
        self.active.insert(
            start.launch.tab,
            Active {
                start: start.clone(),
                live: None,
                last_activity: now,
                requests: 0,
                served_bytes: 0,
            },
        );
        Ok(start)
    }
    fn check_live(a: &Active, l: &Live, policy: &Policy, now: u64) -> Result<(), Error> {
        let r = &a.start.intent.review;
        if l.start != a.start
            || l.policy_revision != r.policy_revision
            || !l.artifact_current
            || now >= a.start.approval_expires_ms
            || l.observed_ms > now
            || now >= l.valid_until_ms
            || l.valid_until_ms - l.observed_ms > MAX_IDLE
            || !valid(l.evidence)
            || !l.isolation.matches(&r.binding)
            || policy.decide(&a.start.intent.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        if let Some(old) = &a.live {
            if now >= old.valid_until_ms {
                return Err(Error::Stale);
            }
            if l.isolation.host != old.isolation.host
                || l.observed_ms < old.observed_ms
                || l.observed_ms == old.observed_ms && l != old
                || l.observed_ms > old.observed_ms && l.evidence == old.evidence
            {
                return Err(Error::Stale);
            }
        }
        Ok(())
    }
    pub fn ready(
        &mut self,
        pool: &mut Pool,
        now: u64,
        l: Live,
        policy: &Policy,
    ) -> Result<(), Error> {
        self.clock(pool, now)?;
        let tab = l.start.launch.tab;
        let a = self.active.get(&tab).ok_or(Error::Stale)?;
        if a.start != l.start || a.live.is_some() {
            return Err(Error::Stale);
        }
        if now.saturating_sub(a.last_activity) >= a.start.intent.review.binding.idle_ms {
            Self::quarantine(pool, tab);
            return Err(Error::Stale);
        }
        if let Err(e) = Self::check_live(a, &l, policy, now)
            .and_then(|_| self.fresh(l.evidence))
            .and_then(|_| self.fresh(l.isolation.evidence))
        {
            Self::quarantine(pool, tab);
            return Err(e);
        }
        if l.evidence == l.isolation.evidence {
            Self::quarantine(pool, tab);
            return Err(Error::Evidence);
        }
        pool.ready_reviewed(Ready {
            launch: l.start.launch.clone(),
            host: l.isolation.host,
            evidence: l.isolation.evidence,
            isolation_verified: true,
        })?;
        self.evidence.insert(l.evidence);
        self.evidence.insert(l.isolation.evidence);
        let a = self.active.get_mut(&tab).ok_or(Error::Stale)?;
        a.live = Some(l);
        a.last_activity = now;
        Ok(())
    }
    pub fn revalidate(
        &mut self,
        pool: &mut Pool,
        now: u64,
        l: &Live,
        policy: &Policy,
    ) -> Result<(), Error> {
        self.clock(pool, now)?;
        let tab = l.start.launch.tab;
        let a = self.active.get(&tab).ok_or(Error::Stale)?;
        if a.start != l.start {
            return Err(Error::Stale);
        }
        if pool
            .entries
            .get(&tab)
            .is_none_or(|e| e.phase != Phase::Ready)
            || a.live.is_none()
        {
            return Err(Error::State);
        }
        if now.saturating_sub(a.last_activity) >= a.start.intent.review.binding.idle_ms {
            Self::quarantine(pool, tab);
            return Err(Error::Stale);
        }
        if let Err(e) = Self::check_live(a, l, policy, now) {
            Self::quarantine(pool, tab);
            return Err(e);
        }
        let old = a.live.as_ref().ok_or(Error::State)?;
        if l != old {
            if let Err(e) = self.fresh(l.evidence) {
                Self::quarantine(pool, tab);
                return Err(e);
            }
            if l.isolation != old.isolation {
                if let Err(e) = self.fresh(l.isolation.evidence) {
                    Self::quarantine(pool, tab);
                    return Err(e);
                }
                if l.evidence == l.isolation.evidence {
                    Self::quarantine(pool, tab);
                    return Err(Error::Evidence);
                }
                self.evidence.insert(l.isolation.evidence);
            }
            self.evidence.insert(l.evidence);
            self.active.get_mut(&tab).ok_or(Error::Stale)?.live = Some(l.clone());
        }
        Ok(())
    }
    /// Host activity only. A generated script cannot keep a host alive.
    pub fn touch(
        &mut self,
        pool: &mut Pool,
        now: u64,
        l: &Live,
        policy: &Policy,
        foreground_user_activity: bool,
    ) -> Result<(), Error> {
        self.revalidate(pool, now, l, policy)?;
        if !foreground_user_activity {
            return Err(Error::Denied);
        }
        self.active
            .get_mut(&l.start.launch.tab)
            .ok_or(Error::Stale)?
            .last_activity = now;
        Ok(())
    }
    /// Resolve a virtual resource by exact manifest path and verified bytes.
    /// No URLs, redirects, file handles, network, or filesystem fallback.
    /// Host serves only the returned bytes with no-sniff and deny-all CSP,
    /// with script/style limited to the exact reviewed virtual origin.
    pub fn resource(
        &mut self,
        pool: &mut Pool,
        now: u64,
        l: &Live,
        policy: &Policy,
        path_requested: &str,
        bytes: &[u8],
    ) -> Result<Resource, Error> {
        self.revalidate(pool, now, l, policy)?;
        if !path(path_requested) || bytes.len() > MAX_FILE {
            return Err(Error::Denied);
        }
        let f = l
            .start
            .intent
            .review
            .manifest
            .files
            .iter()
            .find(|f| f.path == path_requested)
            .ok_or(Error::Denied)?;
        if f.bytes != bytes.len() as u64
            || f.digest != hash(bytes)
            || std::str::from_utf8(bytes).is_err()
        {
            Self::quarantine(pool, l.start.launch.tab);
            return Err(Error::Evidence);
        }
        let a = self
            .active
            .get_mut(&l.start.launch.tab)
            .ok_or(Error::Stale)?;
        if a.requests >= 256
            || a.served_bytes
                .checked_add(f.bytes)
                .is_none_or(|n| n > 8 * 1024 * 1024)
        {
            Self::quarantine(pool, l.start.launch.tab);
            return Err(Error::Limit);
        }
        a.requests += 1;
        a.served_bytes += f.bytes;
        Ok(Resource {
            start: l.start.clone(),
            path: f.path.clone(),
            digest: f.digest,
            bytes: f.bytes,
            mime: f.kind.mime(),
        })
    }
    /// Host drives timers even when UI is hidden. Returns stop intents;
    /// does not claim that processes have exited.
    pub fn expire(
        &mut self,
        pool: &mut Pool,
        now: u64,
        policy: &Policy,
    ) -> Result<Vec<Launch>, Error> {
        self.clock(pool, now)?;
        let mut out = Vec::new();
        for (tab, a) in &self.active {
            let expired = now >= a.start.approval_expires_ms
                || now.saturating_sub(a.last_activity) >= a.start.intent.review.binding.idle_ms
                || a.live.as_ref().is_some_and(|l| now >= l.valid_until_ms)
                || policy.decide(&a.start.intent.request) != Decision::Ask
                || pool
                    .entries
                    .get(tab)
                    .is_some_and(|e| e.phase == Phase::Unknown);
            if expired
                && pool
                    .entries
                    .get(tab)
                    .is_some_and(|e| e.phase != Phase::Stopping)
            {
                out.push(pool.close(*tab)?);
            }
        }
        Ok(out)
    }
    pub fn close(&mut self, pool: &mut Pool, now: u64, start: &Start) -> Result<Launch, Error> {
        self.clock(pool, now)?;
        if self
            .active
            .get(&start.launch.tab)
            .is_none_or(|a| &a.start != start)
        {
            return Err(Error::Stale);
        }
        pool.close(start.launch.tab)
    }
    pub fn exited(&mut self, pool: &mut Pool, now: u64, r: Exit) -> Result<(), Error> {
        self.clock(pool, now)?;
        let tab = r.start.launch.tab;
        let a = self.active.get(&tab).ok_or(Error::Stale)?;
        if a.start != r.start || pool.entries.get(&tab).is_none_or(|e| e.host != r.host) {
            return Err(Error::Stale);
        }
        if !r.process_tree_absent || !r.profile_destroyed || !r.no_requests_in_flight {
            return Err(Error::Evidence);
        }
        self.fresh(r.evidence)?;
        pool.exit_reviewed(&r.start.launch, r.evidence, true)?;
        self.evidence.insert(r.evidence);
        self.active.remove(&tab);
        Ok(())
    }
}
