//! Local, bounded, no-clobber grant/consume/complete records outside CAS.
//! Both nodes require independently confirmed approval of an identical grant.
//! Single use even after restart; no auto retry, no proof of stopped remote
//! effects on timeout. Same-user hostile writes and rollback are out of scope.
use super::{Error, Result, TlsIdentity, hash_id, now_ms, sha};
use ai_model_store::shared::{Namespace, Payload, RefKey, ReplicaDestination, Scope, SharedCas};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
const MAX_RECORD: u64 = 8192;
const MAX_GRANTS: usize = 2048;
const MAX_LIFETIME: u64 = 24 * 60 * 60 * 1000;
const LOCK: &str = "replication.lock";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Source,
    Destination,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantSpec {
    pub source_spki: String,
    pub destination_spki: String,
    pub source_root_sha256: String,
    pub destination_root_sha256: String,
    pub source_ip: IpAddr,
    pub source_port: u16,
    pub destination_ip: IpAddr,
    pub scope: Scope,
    pub key: RefKey,
    pub payload: Payload,
    pub created_ms: u64,
    pub session_epoch: u64,
    pub route: u64,
    pub lease_generation: u64,
    pub issued_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    version: u32,
    nonce: String,
    spec: GrantSpec,
    id: String,
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
fn hash(g: &Grant) -> Result<String> {
    let domain = match g.version {
        1 => "rust-ai-cas-replication-grant-v1",
        2 => "rust-ai-cas-replication-file-grant-v2",
        _ => return Err(Error::Denied),
    };
    Ok(sha(&serde_json::to_vec(&(
        domain, g.version, &g.nonce, &g.spec,
    ))
    .map_err(|_| Error::Integrity)?))
}
fn valid_ip(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_loopback()
        && match ip {
            IpAddr::V4(v) => v.is_private() || v.is_link_local(),
            IpAddr::V6(v) => v.is_unique_local(),
        }
}
impl Grant {
    pub fn issue(spec: GrantSpec, confirmed: bool) -> Result<Self> {
        Self::issue_version(1, spec, confirmed)
    }
    /// A separate grant class and domain; never accepted by the model lease.
    pub fn issue_general(spec: GrantSpec, confirmed: bool) -> Result<Self> {
        Self::issue_version(2, spec, confirmed)
    }
    fn issue_version(version: u32, spec: GrantSpec, confirmed: bool) -> Result<Self> {
        if !confirmed {
            return Err(Error::Denied);
        }
        let mut nonce = [0_u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Integrity)?;
        let mut g = Self {
            version,
            nonce: sha(&nonce),
            spec,
            id: String::new(),
        };
        g.id = hash(&g)?;
        g.validate()?;
        Ok(g)
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn spec(&self) -> &GrantSpec {
        &self.spec
    }
    pub fn is_general(&self) -> bool {
        self.version == 2
    }
    pub fn validate(&self) -> Result<()> {
        let s = &self.spec;
        let model = match s.key.namespace {
            Namespace::Model => hash_id(&s.key.id),
            Namespace::Artifact => s.key.id.strip_prefix("manifest-").is_some_and(hash_id),
            _ => false,
        };
        let scope = &s.scope;
        let general = scope.project.is_some()
            && valid_id(&s.key.id)
            && match s.key.namespace {
                Namespace::Attachment | Namespace::Revision => true,
                Namespace::Artifact => !s.key.id.starts_with("manifest-"),
                _ => false,
            };
        let allowed = match self.version {
            1 => model,
            2 => general,
            _ => false,
        };
        if !allowed
            || !hash_id(&self.nonce)
            || !hash_id(&self.id)
            || self.id != hash(self)?
            || [
                &s.source_spki,
                &s.destination_spki,
                &s.source_root_sha256,
                &s.destination_root_sha256,
                &s.payload.sha256,
            ]
            .iter()
            .any(|h| !hash_id(h))
            || s.source_spki == s.destination_spki
            || !valid_id(&scope.owner)
            || !valid_id(&scope.workspace)
            || scope.project.as_ref().is_some_and(|x| !valid_id(x))
            || scope.conversation.as_ref().is_some_and(|x| !valid_id(x))
            || !valid_ip(s.source_ip)
            || !valid_ip(s.destination_ip)
            || s.source_ip == s.destination_ip
            || s.source_ip.is_ipv4() != s.destination_ip.is_ipv4()
            || s.source_port == 0
            || (self.version == 1 && s.payload.bytes == 0)
            || s.payload.bytes > i64::MAX as u64
            || s.created_ms > s.issued_ms
            || s.session_epoch == 0
            || s.route == 0
            || s.lease_generation == 0
            || s.expires_ms <= s.issued_ms
            || s.expires_ms - s.issued_ms > MAX_LIFETIME
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub(super) fn check_time(&self, now: u64) -> Result<()> {
        self.validate()?;
        if now < self.spec.issued_ms || now >= self.spec.expires_ms {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState {
    Approved,
    Spent,
    Completed,
    Revoked,
    ReconciledDestination,
}

/// Local observation only; never evidence of a source ACK or remote durability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DestinationObservation {
    Missing,
    VerifiedLive,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DestinationReview {
    pub grant_id: String,
    pub spent_ms: u64,
    pub observation: DestinationObservation,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UncertainGrant {
    pub grant_id: String,
    pub role: Role,
    pub spent_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UncertainPage {
    pub items: Vec<UncertainGrant>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    grant: Grant,
    role: Role,
    state: TransferState,
    at: u64,
    sha256: String,
}
fn record_hash(r: &Record) -> Result<String> {
    Ok(sha(&serde_json::to_vec(&(
        "rust-ai-cas-approval-v1",
        &r.grant,
        r.role,
        r.state,
        r.at,
    ))
    .map_err(|_| Error::Integrity)?))
}
fn name(id: &str, state: TransferState) -> String {
    let p = match state {
        TransferState::Approved => "approved",
        TransferState::Spent => "spent",
        TransferState::Completed => "completed",
        TransferState::Revoked => "revoked",
        TransferState::ReconciledDestination => "reconciled-destination",
    };
    format!("{p}-{id}.json")
}
fn no_link(m: &fs::Metadata) -> Result<()> {
    if m.file_type().is_symlink() {
        return Err(Error::Denied);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Denied);
        }
    }
    Ok(())
}
fn directory(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_dir() {
        return Err(Error::Denied);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if m.permissions().mode() & 0o077 != 0 {
            return Err(Error::Denied);
        }
    }
    Ok(())
}
fn file(p: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_file() {
        return Err(Error::Denied);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 || m.mode() & 0o077 != 0 {
            return Err(Error::Denied);
        }
    }
    Ok(m)
}
fn read(p: &Path) -> Result<Record> {
    if file(p)?.len() > MAX_RECORD {
        return Err(Error::Limit);
    }
    let mut raw = Vec::new();
    File::open(p)?.take(MAX_RECORD + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_RECORD {
        return Err(Error::Limit);
    }
    let r: Record = serde_json::from_slice(&raw).map_err(|_| Error::Integrity)?;
    r.grant.validate()?;
    if r.sha256 != record_hash(&r)? || r.at < r.grant.spec.issued_ms {
        return Err(Error::Integrity);
    }
    Ok(r)
}
struct History {
    approval: Record,
    spent: Option<Record>,
    completed: Option<Record>,
    revoked: Option<Record>,
    reconciled: Option<Record>,
}
impl History {
    fn state(&self) -> TransferState {
        if self.reconciled.is_some() {
            TransferState::ReconciledDestination
        } else if self.completed.is_some() {
            TransferState::Completed
        } else if self.spent.is_some() {
            TransferState::Spent
        } else if self.revoked.is_some() {
            TransferState::Revoked
        } else {
            TransferState::Approved
        }
    }
}
pub struct GrantLedger {
    root: PathBuf,
    _lock: File,
}
impl GrantLedger {
    pub fn open(root: &Path) -> Result<Self> {
        directory(root)?;
        let root = root.canonicalize()?;
        let path = root.join(LOCK);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                file(&path)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lock = opts.open(path)?;
        FileExt::try_lock_exclusive(&lock).map_err(|_| Error::Busy)?;
        let ledger = Self { root, _lock: lock };
        ledger.histories()?;
        Ok(ledger)
    }
    fn histories(&self) -> Result<BTreeMap<String, History>> {
        let mut approved = BTreeMap::new();
        let mut rest = Vec::new();
        let mut count = 0_usize;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let n = e.file_name().into_string().map_err(|_| Error::Denied)?;
            if n == LOCK {
                file(&e.path())?;
                continue;
            }
            count += 1;
            if count > MAX_GRANTS * 3 {
                return Err(Error::Limit);
            }
            let r = read(&e.path())?;
            if n != name(r.grant.id(), r.state) {
                return Err(Error::Integrity);
            }
            if r.state == TransferState::Approved {
                if r.at >= r.grant.spec.expires_ms
                    || approved
                        .insert(
                            r.grant.id().to_owned(),
                            History {
                                approval: r,
                                spent: None,
                                completed: None,
                                revoked: None,
                                reconciled: None,
                            },
                        )
                        .is_some()
                {
                    return Err(Error::Integrity);
                }
            } else {
                rest.push(r);
            }
        }
        if approved.len() > MAX_GRANTS {
            return Err(Error::Limit);
        }
        for r in rest {
            let h = approved.get_mut(r.grant.id()).ok_or(Error::Integrity)?;
            if h.approval.grant != r.grant || h.approval.role != r.role || r.at < h.approval.at {
                return Err(Error::Integrity);
            }
            let target = match r.state {
                TransferState::Spent => &mut h.spent,
                TransferState::Completed => &mut h.completed,
                TransferState::Revoked => &mut h.revoked,
                TransferState::ReconciledDestination => &mut h.reconciled,
                _ => return Err(Error::Integrity),
            };
            if target.replace(r).is_some() {
                return Err(Error::Integrity);
            }
        }
        for h in approved.values() {
            if h.revoked.is_some() && (h.spent.is_some() || h.completed.is_some())
                || h.spent
                    .as_ref()
                    .is_some_and(|r| r.at >= r.grant.spec.expires_ms)
                || h.completed
                    .as_ref()
                    .is_some_and(|r| h.spent.as_ref().is_none_or(|s| r.at < s.at))
                || h.reconciled.as_ref().is_some_and(|r| {
                    r.role != Role::Destination
                        || h.completed.is_some()
                        || h.revoked.is_some()
                        || h.spent.as_ref().is_none_or(|s| r.at < s.at)
                })
            {
                return Err(Error::Integrity);
            }
        }
        Ok(approved)
    }
    fn write(&self, grant: &Grant, role: Role, state: TransferState, at: u64) -> Result<()> {
        let mut r = Record {
            grant: grant.clone(),
            role,
            state,
            at,
            sha256: String::new(),
        };
        r.sha256 = record_hash(&r)?;
        let bytes = serde_json::to_vec(&r).map_err(|_| Error::Integrity)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(Error::Limit);
        }
        let mut f = NamedTempFile::new_in(&self.root)?;
        f.write_all(&bytes)?;
        f.as_file().sync_all()?;
        f.persist_noclobber(self.root.join(name(grant.id(), state)))
            .map_err(|e| Error::Io(e.error))?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
    fn binding(
        &self,
        cas: &SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        role: Role,
    ) -> Result<()> {
        cas.check_replica_ledger_root(&self.root)?;
        let s = g.spec();
        let (pin, root) = match role {
            Role::Source => (&s.source_spki, &s.source_root_sha256),
            Role::Destination => (&s.destination_spki, &s.destination_root_sha256),
        };
        if identity.spki_sha256() != pin || cas.replica_root_sha256() != *root {
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Explicit local approval, independent of any wire request. Caller
    /// must establish pairing, epoch, route and project permission first.
    pub fn approve(
        &self,
        cas: &SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        role: Role,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed || g.is_general() {
            return Err(Error::Denied);
        }
        let now = now_ms()?;
        g.check_time(now)?;
        self.binding(cas, identity, g, role)?;
        self.approve_at(g, role, now)
    }
    /// Explicit local approval of general-file egress/ingress. The grant
    /// binds exact project/reference/payload, both pins and both routes.
    /// Operator still establishes permission and verifies peer out of band.
    pub fn approve_general(
        &self,
        cas: &SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        role: Role,
        expected_grant_id: &str,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed || !g.is_general() || expected_grant_id != g.id() {
            return Err(Error::Denied);
        }
        let now = now_ms()?;
        g.check_time(now)?;
        self.binding(cas, identity, g, role)?;
        self.approve_at(g, role, now)
    }
    /// Coordinator-side approval checks an exact active Model DataLease and
    /// the authenticated peer fingerprint, epoch, route and generation.
    /// The other node still needs its separate local approval.
    pub fn approve_coordinator(
        &self,
        cas: &SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        role: Role,
        coordinator: &crate::control::Coordinator,
        lease: crate::control::DataLease,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed || g.is_general() {
            return Err(Error::Denied);
        }
        let endpoint = coordinator
            .model_data_endpoint(lease)
            .map_err(|_| Error::Denied)?;
        let s = g.spec();
        let remote = match role {
            Role::Source => &s.destination_spki,
            Role::Destination => &s.source_spki,
        };
        let remote_hex = lease
            .session
            .peer
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        if remote != &remote_hex
            || s.session_epoch != lease.session.epoch
            || s.route != lease.route
            || s.lease_generation != lease.generation
            || match role {
                Role::Source => {
                    endpoint.source != s.source_ip || endpoint.destination.ip() != s.destination_ip
                }
                Role::Destination => {
                    endpoint.source != s.destination_ip
                        || endpoint.destination.ip() != s.source_ip
                        || endpoint.destination.port() != s.source_port
                }
            }
        {
            return Err(Error::Denied);
        }
        self.approve(cas, identity, g, role, true)
    }
    fn approve_at(&self, g: &Grant, role: Role, now: u64) -> Result<()> {
        g.check_time(now)?;
        let h = self.histories()?;
        if h.len() >= MAX_GRANTS {
            return Err(Error::Limit);
        }
        if h.contains_key(g.id()) {
            return Err(Error::Stale);
        }
        self.write(g, role, TransferState::Approved, now)
    }
    pub fn state(&self, id: &str) -> Result<Option<TransferState>> {
        if !hash_id(id) {
            return Err(Error::Denied);
        }
        Ok(self.histories()?.get(id).map(History::state))
    }
    pub(super) fn check(
        &self,
        cas: &SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        role: Role,
        now: u64,
    ) -> Result<()> {
        g.check_time(now)?;
        self.binding(cas, identity, g, role)?;
        self.approved(g, role, now)
    }
    fn approved(&self, g: &Grant, role: Role, now: u64) -> Result<()> {
        let all = self.histories()?;
        let h = all.get(g.id()).ok_or(Error::Denied)?;
        if &h.approval.grant != g
            || h.approval.role != role
            || h.state() != TransferState::Approved
            || now < h.approval.at
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub(super) fn consume(&self, g: &Grant, role: Role, now: u64) -> Result<()> {
        g.check_time(now)?;
        self.approved(g, role, now)?;
        self.write(g, role, TransferState::Spent, now)
    }
    pub(super) fn complete(&self, g: &Grant, role: Role, now: u64) -> Result<()> {
        let all = self.histories()?;
        let h = all.get(g.id()).ok_or(Error::Denied)?;
        let spent = h.spent.as_ref().ok_or(Error::Stale)?;
        if &h.approval.grant != g
            || h.approval.role != role
            || h.state() != TransferState::Spent
            || now < spent.at
        {
            return Err(Error::Stale);
        }
        self.write(g, role, TransferState::Completed, now)
    }
    /// Bounded keyset inventory of spent, unresolved grants. IDs are local
    /// ledger identifiers, not credentials. Does not expose payloads or scopes.
    pub fn uncertain_page(&self, after: Option<&str>, limit: usize) -> Result<UncertainPage> {
        if limit == 0 || limit > 128 || after.is_some_and(|id| !hash_id(id)) {
            return Err(Error::Limit);
        }
        let mut items = Vec::new();
        let mut more = false;
        for (id, h) in self.histories()? {
            if after.is_some_and(|a| id.as_str() <= a) || h.state() != TransferState::Spent {
                continue;
            }
            if items.len() == limit {
                more = true;
                break;
            }
            let spent = h.spent.as_ref().ok_or(Error::Integrity)?;
            items.push(UncertainGrant {
                grant_id: id,
                role: spent.role,
                spent_ms: spent.at,
            });
        }
        let next = if more {
            items.last().map(|x| x.grant_id.clone())
        } else {
            None
        };
        Ok(UncertainPage { items, next })
    }
    fn spent_destination(&self, g: &Grant) -> Result<u64> {
        g.validate()?;
        let all = self.histories()?;
        let h = all.get(g.id()).ok_or(Error::Denied)?;
        if &h.approval.grant != g
            || h.approval.role != Role::Destination
            || h.state() != TransferState::Spent
        {
            return Err(Error::Stale);
        }
        Ok(h.spent.as_ref().ok_or(Error::Integrity)?.at)
    }
    async fn review_destination_content(
        &self,
        cas: &mut SharedCas,
        g: &Grant,
    ) -> Result<DestinationReview> {
        let spent_ms = self.spent_destination(g)?;
        cas.check_replica_ledger_root(&self.root)?;
        let s = g.spec();
        if cas.replica_root_sha256() != s.destination_root_sha256 {
            return Err(Error::Denied);
        }
        let state = if g.is_general() {
            cas.general_replica_destination(&s.scope, &s.key, &s.payload, s.created_ms)
                .await?
        } else {
            cas.replica_destination(&s.scope, &s.key, &s.payload, s.created_ms)
                .await?
        };
        let observation = match state {
            ReplicaDestination::Missing => DestinationObservation::Missing,
            ReplicaDestination::AlreadyPresent => DestinationObservation::VerifiedLive,
        };
        Ok(DestinationReview {
            grant_id: g.id().into(),
            spent_ms,
            observation,
        })
    }
    /// Read-only recovery after uncertain publication; expiration does not
    /// prevent inspection. Exact local identity and root remain mandatory.
    /// Missing is not proof that no transfer ever committed.
    pub async fn review_destination(
        &self,
        cas: &mut SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
    ) -> Result<DestinationReview> {
        self.binding(cas, identity, g, Role::Destination)?;
        self.review_destination_content(cas, g).await
    }
    async fn apply_destination_review(
        &self,
        cas: &mut SharedCas,
        g: &Grant,
        expected: &DestinationReview,
        confirmed: bool,
    ) -> Result<DestinationReview> {
        if !confirmed {
            return Err(Error::Denied);
        }
        if expected.observation != DestinationObservation::VerifiedLive {
            return Err(Error::Stale);
        }
        let fresh = self.review_destination_content(cas, g).await?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        let now = now_ms()?;
        if now < fresh.spent_ms {
            return Err(Error::Stale);
        }
        // Separate terminal state: this records verified local presence,
        // not causal attribution, a network ACK, or remote completion.
        self.write(
            g,
            Role::Destination,
            TransferState::ReconciledDestination,
            now,
        )?;
        Ok(fresh)
    }
    /// Explicit local reconciliation under the cooperating CAS and ledger
    /// locks. No socket, transfer, retry, tombstone clearing or remote ACK.
    pub async fn reconcile_destination(
        &self,
        cas: &mut SharedCas,
        identity: &TlsIdentity,
        g: &Grant,
        expected: &DestinationReview,
        confirmed: bool,
    ) -> Result<DestinationReview> {
        self.binding(cas, identity, g, Role::Destination)?;
        self.apply_destination_review(cas, g, expected, confirmed)
            .await
    }
    /// Revocation only before consumption. Spent is uncertain until the
    /// host reconciles physical effects; never reset or reuse a nonce.
    pub fn revoke(&self, g: &Grant, role: Role, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(Error::Denied);
        }
        let now = now_ms()?;
        self.approved(g, role, now)?;
        self.write(g, role, TransferState::Revoked, now)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn grant() -> Result<Grant> {
        Grant::issue(
            GrantSpec {
                source_spki: "a".repeat(64),
                destination_spki: "b".repeat(64),
                source_root_sha256: "c".repeat(64),
                destination_root_sha256: "d".repeat(64),
                source_ip: IpAddr::from([192, 168, 1, 1]),
                source_port: 9443,
                destination_ip: IpAddr::from([192, 168, 1, 2]),
                scope: Scope {
                    owner: "owner".into(),
                    workspace: "w".into(),
                    project: Some("p".into()),
                    conversation: None,
                },
                key: RefKey {
                    namespace: Namespace::Model,
                    id: "e".repeat(64),
                },
                payload: Payload {
                    sha256: "f".repeat(64),
                    bytes: 3,
                },
                created_ms: 1,
                session_epoch: 1,
                route: 2,
                lease_generation: 3,
                issued_ms: 2,
                expires_ms: 100,
            },
            true,
        )
    }
    #[test]
    fn spent_grant_cannot_replay_after_reopen() -> Result<()> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        let g = grant()?;
        let l = GrantLedger::open(d.path())?;
        l.approve_at(&g, Role::Source, 3)?;
        assert!(l.consume(&g, Role::Destination, 4).is_err());
        l.consume(&g, Role::Source, 4)?;
        drop(l);
        let l = GrantLedger::open(d.path())?;
        assert_eq!(l.state(g.id())?, Some(TransferState::Spent));
        assert!(l.consume(&g, Role::Source, 5).is_err());
        assert!(l.approve_at(&g, Role::Source, 5).is_err());
        l.complete(&g, Role::Source, 6)?;
        assert_eq!(l.state(g.id())?, Some(TransferState::Completed));
        Ok(())
    }
    #[test]
    fn grant_rejects_scope_mutation_expiry_and_nonlocal_route() -> Result<()> {
        let g = grant()?;
        assert!(g.check_time(100).is_err());
        assert!(g.check_time(1).is_err());
        let mut changed = g.clone();
        changed.spec.scope.project = Some("other".into());
        assert!(changed.validate().is_err());
        let mut spec = g.spec.clone();
        spec.source_ip = IpAddr::from([8, 8, 8, 8]);
        assert!(Grant::issue(spec, true).is_err());
        let mut spec = g.spec.clone();
        spec.key.namespace = Namespace::Attachment;
        assert!(Grant::issue(spec, true).is_err());
        Ok(())
    }

    #[test]
    fn file_grant_is_separate_project_bound_and_single_use() -> Result<()> {
        let mut spec = grant()?.spec.clone();
        spec.key = RefKey {
            namespace: Namespace::Attachment,
            id: "file".into(),
        };
        assert!(Grant::issue(spec.clone(), true).is_err());
        assert!(Grant::issue_general(spec.clone(), false).is_err());
        let g = Grant::issue_general(spec.clone(), true)?;
        assert!(g.is_general());
        let mut tampered = g.clone();
        tampered.version = 1;
        assert!(tampered.validate().is_err());
        let mut tampered = g.clone();
        tampered.spec.key.id = "other".into();
        assert!(tampered.validate().is_err());
        spec.scope.project = None;
        assert!(Grant::issue_general(spec.clone(), true).is_err());
        spec.scope.project = Some("p".into());
        spec.key.namespace = Namespace::Artifact;
        spec.key.id = format!("manifest-{}", "e".repeat(64));
        assert!(Grant::issue_general(spec.clone(), true).is_err());
        spec.key.namespace = Namespace::Revision;
        spec.key.id = "r".into();
        spec.payload.bytes = 0;
        assert!(Grant::issue_general(spec, true).is_ok());
        let dir = private_temp()?;
        let l = GrantLedger::open(dir.path())?;
        l.approve_at(&g, Role::Destination, 3)?;
        l.consume(&g, Role::Destination, 4)?;
        drop(l);
        let l = GrantLedger::open(dir.path())?;
        assert!(l.consume(&g, Role::Destination, 5).is_err());
        assert_eq!(l.state(g.id())?, Some(TransferState::Spent));
        Ok(())
    }

    fn private_temp() -> Result<tempfile::TempDir> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(d)
    }
    #[test]
    fn uncertain_inventory_is_bounded_and_excludes_completed() -> Result<()> {
        let d = private_temp()?;
        let l = GrantLedger::open(d.path())?;
        let a = grant()?;
        let b = grant()?;
        let c = grant()?;
        for g in [&a, &b, &c] {
            l.approve_at(g, Role::Source, 3)?;
            l.consume(g, Role::Source, 4)?;
        }
        l.complete(&c, Role::Source, 5)?;
        let first = l.uncertain_page(None, 1)?;
        assert_eq!(first.items.len(), 1);
        let cursor = first.next.as_deref().ok_or(Error::Integrity)?;
        let second = l.uncertain_page(Some(cursor), 1)?;
        assert_eq!(second.items.len(), 1);
        assert!(second.next.is_none());
        assert_ne!(first.items[0].grant_id, second.items[0].grant_id);
        assert!(l.uncertain_page(None, 0).is_err());
        assert!(l.uncertain_page(Some("bad"), 1).is_err());
        assert!(l.spent_destination(&a).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn destination_recovery_requires_live_exact_verified_content() -> Result<()> {
        let d = private_temp()?;
        let ld = private_temp()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let l = GrantLedger::open(ld.path())?;
        let mut spec = grant()?.spec.clone();
        spec.destination_root_sha256 = cas.replica_root_sha256();
        spec.payload.sha256 = sha(b"abc");
        let g = Grant::issue(spec, true)?;
        l.approve_at(&g, Role::Destination, 3)?;
        l.consume(&g, Role::Destination, 4)?;
        let missing = l.review_destination_content(&mut cas, &g).await?;
        assert_eq!(missing.observation, DestinationObservation::Missing);
        assert!(
            l.apply_destination_review(&mut cas, &g, &missing, true)
                .await
                .is_err()
        );
        let s = g.spec();
        let limits = ai_model_store::shared::Limits {
            max_blob_bytes: 1024,
            max_library_bytes: 1024,
            free_margin_bytes: 0,
        };
        cas.put(
            &s.scope,
            &s.key,
            &s.payload,
            s.created_ms,
            limits,
            b"abc".as_slice(),
            |_| true,
        )
        .await?;
        let review = l.review_destination_content(&mut cas, &g).await?;
        assert_eq!(review.observation, DestinationObservation::VerifiedLive);
        assert!(
            l.apply_destination_review(&mut cas, &g, &review, false)
                .await
                .is_err()
        );
        let mut stale = review.clone();
        stale.spent_ms += 1;
        assert!(
            l.apply_destination_review(&mut cas, &g, &stale, true)
                .await
                .is_err()
        );
        l.apply_destination_review(&mut cas, &g, &review, true)
            .await?;
        assert_eq!(l.state(g.id())?, Some(TransferState::ReconciledDestination));
        assert!(l.complete(&g, Role::Destination, now_ms()?).is_err());
        assert!(l.consume(&g, Role::Destination, 5).is_err());
        drop(l);
        let l = GrantLedger::open(ld.path())?;
        assert_eq!(l.state(g.id())?, Some(TransferState::ReconciledDestination));
        assert!(l.uncertain_page(None, 16)?.items.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn destination_recovery_rechecks_retirement_after_review() -> Result<()> {
        let d = private_temp()?;
        let ld = private_temp()?;
        let mut cas = SharedCas::initialize(d.path()).await?;
        let l = GrantLedger::open(ld.path())?;
        let mut spec = grant()?.spec.clone();
        spec.destination_root_sha256 = cas.replica_root_sha256();
        spec.payload.sha256 = sha(b"abc");
        let g = Grant::issue(spec, true)?;
        let s = g.spec();
        l.approve_at(&g, Role::Destination, 3)?;
        l.consume(&g, Role::Destination, 4)?;
        let limits = ai_model_store::shared::Limits {
            max_blob_bytes: 1024,
            max_library_bytes: 1024,
            free_margin_bytes: 0,
        };
        cas.put(
            &s.scope,
            &s.key,
            &s.payload,
            s.created_ms,
            limits,
            b"abc".as_slice(),
            |_| true,
        )
        .await?;
        let review = l.review_destination_content(&mut cas, &g).await?;
        cas.retire(&s.scope, &s.key, &s.payload, 10, true).await?;
        assert!(
            l.apply_destination_review(&mut cas, &g, &review, true)
                .await
                .is_err()
        );
        assert_eq!(l.state(g.id())?, Some(TransferState::Spent));
        Ok(())
    }
}
