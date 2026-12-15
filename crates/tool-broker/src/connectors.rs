//! F17 lab: metadata, explicit account bindings and revocable exposure.
//! Trusted host inputs only. No auth, transport, vault, persistence or execution.
pub mod invocation;
pub mod selection;

use crate::toolset::{ToolDescriptor, ToolExposureMode, ToolKey};
use crate::{Action, Scope};
use std::collections::BTreeMap;

/// Offline seeds are labels only: no endpoint, OAuth or tool claims.
pub const INITIAL_CATALOG: [&str; 5] = ["vercel", "stripe", "neon", "clerk", "supabase"];
const MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Missing,
    Unavailable,
    Stale,
    Denied,
    Clock,
    Duplicate,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Test,
    Production,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    RemoteHttp,
    LocalStdio,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub connector: String,
    pub version: String,
    pub manifest_sha256: [u8; 32],
    pub transport: Transport,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AccountKey {
    pub connector: String,
    pub account: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub key: AccountKey,
    pub manifest_sha256: [u8; 32],
    /// Trusted digest of canonical account/resource/audience selection. No token.
    pub target_sha256: [u8; 32],
    pub environment: Environment,
    pub policy_revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Installed,
    Connected,
    Enabled,
    Expired,
    Blocked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    SeparatePolicy,
    SpecificApproval,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exposure {
    epoch: [u8; 32],
    scope: Scope,
    revision: u64,
    binding: Binding,
    descriptor: ToolDescriptor,
}
struct Account {
    binding: Binding,
    expires_ms: u64,
    // Host-filtered intersection of upstream discovery and effective upper grants.
    tools: BTreeMap<ToolKey, (ToolDescriptor, ToolExposureMode)>,
}

/// One exact conversation. Owner/target and every descriptor are bound to a
/// revision. New instances must not accept exposures from earlier instances.
pub struct ConnectorManager {
    scope: Scope,
    epoch: [u8; 32],
    revision: u64,
    observed_ms: u64,
    installed: BTreeMap<String, Manifest>,
    accounts: BTreeMap<AccountKey, Account>,
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn digest(d: &[u8; 32]) -> bool {
    *d != [0; 32]
}
impl ConnectorManager {
    /// Epoch must be unique and trusted (not supplied by an agent). No RNG here.
    pub fn new(scope: Scope, epoch: [u8; 32]) -> Result<Self, Error> {
        if scope.conversation.is_none() || !digest(&epoch) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            epoch,
            revision: 0,
            observed_ms: 0,
            installed: BTreeMap::new(),
            accounts: BTreeMap::new(),
        })
    }
    fn bump(&mut self) -> Result<(), Error> {
        let Some(next) = self.revision.checked_add(1) else {
            self.accounts.clear();
            return Err(Error::Limit);
        };
        self.revision = next;
        Ok(())
    }
    fn observe(&mut self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.observed_ms {
            return Err(Error::Clock);
        }
        self.observed_ms = now_ms;
        Ok(())
    }
    /// Trusted installation review (including update/rollback). Metadata only.
    /// No executable is downloaded, and every account for this connector is dropped.
    pub fn install_reviewed(&mut self, manifest: Manifest) -> Result<(), Error> {
        if !part(&manifest.connector)
            || !part(&manifest.version)
            || !digest(&manifest.manifest_sha256)
        {
            return Err(Error::Invalid);
        }
        if !self.installed.contains_key(&manifest.connector) && self.installed.len() >= MAX_ENTRIES
        {
            return Err(Error::Limit);
        }
        self.bump()?;
        self.accounts
            .retain(|key, _| key.connector != manifest.connector);
        self.installed.insert(manifest.connector.clone(), manifest);
        Ok(())
    }
    pub(crate) fn restore_remote_manifests(&mut self, manifests:Vec<Manifest>)->Result<(),Error>{
        if self.revision!=0||!self.installed.is_empty()||!self.accounts.is_empty()||manifests.len()>MAX_ENTRIES{return Err(Error::Denied);}
        let mut next=BTreeMap::new();
        for m in manifests{
            if m.transport!=Transport::RemoteHttp||!part(&m.connector)||!part(&m.version)||!digest(&m.manifest_sha256){
                return Err(Error::Invalid);
            }
            if next.insert(m.connector.clone(),m).is_some(){return Err(Error::Duplicate);}
        }
        self.bump()?;self.installed=next;Ok(())
    }
    pub fn uninstall(&mut self, connector: &str) -> Result<(), Error> {
        self.bump()?;
        self.accounts.retain(|key, _| key.connector != connector);
        self.installed.remove(connector);
        Ok(())
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn installed(&self) -> impl Iterator<Item = &Manifest> {
        self.installed.values()
    }
    /// Revokes old observations before processing refresh. Never fall back to an
    /// earlier account or cached schema when validation fails. Host must supply
    /// verified live discovery, expiry and effective grant intersection.
    pub fn observe_connection(
        &mut self,
        binding: Binding,
        descriptors: Vec<ToolDescriptor>,
        now_ms: u64,
        expires_ms: u64,
    ) -> Result<(), Error> {
        self.disconnect(&binding.key)?;
        self.observe(now_ms)?;
        let manifest = self
            .installed
            .get(&binding.key.connector)
            .ok_or(Error::Missing)?;
        if !part(&binding.key.account)
            || binding.manifest_sha256 != manifest.manifest_sha256
            || !digest(&binding.target_sha256)
            || binding.policy_revision == 0
            || expires_ms <= now_ms
        {
            return Err(Error::Invalid);
        }
        if descriptors.len() > MAX_ENTRIES
            || self.accounts.len() >= MAX_ENTRIES
            || self.accounts.values().map(|a| a.tools.len()).sum::<usize>() + descriptors.len()
                > MAX_ENTRIES
        {
            return Err(Error::Limit);
        }
        let mut tools = BTreeMap::new();
        for d in descriptors {
            if d.key.connector != binding.key.connector
                || d.key.account != binding.key.account
                || d.key.version != manifest.version
                || !part(&d.key.name)
                || !digest(&d.schema_sha256)
                || d.description.trim().is_empty()
                || d.description.len() > 512
                || d.description.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            if tools
                .insert(d.key.clone(), (d, ToolExposureMode::Off))
                .is_some()
            {
                return Err(Error::Duplicate);
            }
        }
        self.accounts.insert(
            binding.key.clone(),
            Account {
                binding,
                expires_ms,
                tools,
            },
        );
        Ok(())
    }
    /// Invalidate selected account observations with one revision fence.
    pub(crate) fn invalidate_connectors(
        &mut self,
        ids: &std::collections::BTreeSet<String>,
    ) -> Result<(), Error> {
        if ids.is_empty() {
            return Ok(());
        }
        self.bump()?;
        self.accounts.retain(|key, _| !ids.contains(&key.connector));
        Ok(())
    }

    pub fn disconnect(&mut self, key: &AccountKey) -> Result<(), Error> {
        self.bump()?;
        self.accounts.remove(key);
        Ok(())
    }
    /// Host must call for every effective permission change, not only UI toggles.
    pub fn revoke_all(&mut self) -> Result<(), Error> {
        self.bump()?;
        self.accounts.clear();
        Ok(())
    }
    fn account(&self, binding: &Binding, now_ms: u64) -> Result<&Account, Error> {
        let a = self.accounts.get(&binding.key).ok_or(Error::Unavailable)?;
        if a.binding != *binding {
            return Err(Error::Stale);
        }
        if now_ms >= a.expires_ms {
            return Err(Error::Unavailable);
        }
        Ok(a)
    }
    pub fn health(&mut self, key: &AccountKey, now_ms: u64) -> Result<Health, Error> {
        self.observe(now_ms)?;
        if !self.installed.contains_key(&key.connector) {
            return Err(Error::Missing);
        }
        Ok(match self.accounts.get(key) {
            None => Health::Installed,
            Some(a) if now_ms >= a.expires_ms => Health::Expired,
            Some(a) if a.tools.is_empty() => Health::Blocked,
            Some(a)
                if a.tools
                    .values()
                    .any(|(_, mode)| *mode != ToolExposureMode::Off) =>
            {
                Health::Enabled
            }
            Some(_) => Health::Connected,
        })
    }
    /// Only tools present in the host-filtered set may be selected.
    pub fn select(
        &mut self,
        binding: &Binding,
        key: &ToolKey,
        mode: ToolExposureMode,
        now_ms: u64,
    ) -> Result<(), Error> {
        self.observe(now_ms)?;
        let a = self.account(binding, now_ms)?;
        let (_, previous) = a.tools.get(key).ok_or(Error::Denied)?;
        if *previous == mode {
            return Ok(());
        }
        self.bump()?;
        let a = self
            .accounts
            .get_mut(&binding.key)
            .ok_or(Error::Unavailable)?;
        a.tools.get_mut(key).ok_or(Error::Denied)?.1 = mode;
        Ok(())
    }
    /// Return metadata only; schemas remain lazy in F10. No secrets or endpoint.
    pub fn exposed(
        &mut self,
        binding: &Binding,
        prompt_only: bool,
        now_ms: u64,
    ) -> Result<Vec<(ToolDescriptor, ToolExposureMode)>, Error> {
        self.observe(now_ms)?;
        let a = self.account(binding, now_ms)?;
        Ok(a.tools
            .values()
            .filter(|(_, mode)| {
                *mode != ToolExposureMode::Off
                    && (!prompt_only || *mode == ToolExposureMode::AlwaysExposed)
            })
            .cloned()
            .collect())
    }
    pub fn exposure(
        &mut self,
        binding: &Binding,
        key: &ToolKey,
        now_ms: u64,
    ) -> Result<Exposure, Error> {
        self.observe(now_ms)?;
        let a = self.account(binding, now_ms)?;
        let (descriptor, mode) = a.tools.get(key).ok_or(Error::Denied)?;
        if *mode == ToolExposureMode::Off {
            return Err(Error::Denied);
        }
        Ok(Exposure {
            scope: self.scope.clone(),
            revision: self.revision,
            binding: binding.clone(),
            descriptor: descriptor.clone(),
            epoch: self.epoch,
        })
    }
    /// Preflight only. A real adapter also checks F10 handle, canonical args,
    /// policy authorization, live target/audience, and transport security.
    pub fn preflight(
        &mut self,
        exposure: &Exposure,
        live: &Binding,
        now_ms: u64,
    ) -> Result<Review, Error> {
        self.observe(now_ms)?;
        if exposure.scope != self.scope
            || exposure.epoch != self.epoch
            || exposure.revision != self.revision
            || exposure.binding != *live
        {
            return Err(Error::Stale);
        }
        let a = self.account(live, now_ms)?;
        let (d, mode) = a.tools.get(&exposure.descriptor.key).ok_or(Error::Denied)?;
        if *mode == ToolExposureMode::Off || *d != exposure.descriptor {
            return Err(Error::Denied);
        }
        Ok(
            if d.action != Action::Read || live.environment == Environment::Production {
                Review::SpecificApproval
            } else {
                Review::SeparatePolicy
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceTool {
    pub descriptor: ToolDescriptor,
    pub mode: ToolExposureMode,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceAccount {
    pub key: AccountKey,
    pub health: Health,
    pub expires_ms: u64,
    pub tools: Vec<MarketplaceTool>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceSnapshot {
    pub revision: u64,
    pub installed: Vec<Manifest>,
    pub accounts: Vec<MarketplaceAccount>,
}

impl ConnectorManager {
    /// Trusted host view for the exact conversation. Never contains tokens,
    /// endpoints, schema bodies or target digests. Expired tools are hidden.
    pub fn marketplace_snapshot(&mut self, now: u64) -> Result<MarketplaceSnapshot, Error> {
        self.observe(now)?;
        let accounts = self.accounts.iter().map(|(key, account)| {
            let expired = now >= account.expires_ms;
            let health = if expired { Health::Expired }
                else if account.tools.is_empty() { Health::Blocked }
                else if account.tools.values().any(|(_, mode)| *mode != ToolExposureMode::Off) { Health::Enabled }
                else { Health::Connected };
            let tools = if expired { Vec::new() } else {
                account.tools.values().map(|(descriptor, mode)| MarketplaceTool {
                    descriptor: descriptor.clone(), mode: *mode,
                }).collect()
            };
            MarketplaceAccount { key: key.clone(), health, expires_ms: account.expires_ms, tools }
        }).collect();
        Ok(MarketplaceSnapshot { revision: self.revision,
            installed: self.installed.values().cloned().collect(), accounts })
    }

    fn require_revision(&self, expected: u64) -> Result<(), Error> {
        if self.revision == expected { Ok(()) } else { Err(Error::Stale) }
    }

    /// CAS entrypoints for authenticated host consumers. The caller still
    /// verifies user approval, exact binding and manifest provenance.
    pub fn install_at_revision(&mut self, expected: u64, manifest: Manifest) -> Result<(), Error> {
        self.require_revision(expected)?;
        self.install_reviewed(manifest)
    }
    pub fn uninstall_at_revision(&mut self, expected: u64, connector: &str) -> Result<(), Error> {
        self.require_revision(expected)?;
        self.uninstall(connector)
    }
    pub fn disconnect_at_revision(&mut self, expected: u64, key: &AccountKey) -> Result<(), Error> {
        self.require_revision(expected)?;
        self.disconnect(key)
    }
    pub fn select_at_revision(&mut self, expected: u64, binding: &Binding, key: &ToolKey,
        mode: ToolExposureMode, now: u64) -> Result<(), Error> {
        self.require_revision(expected)?;
        self.select(binding, key, mode, now)
    }

    /// Replace F10 from live F17 selections intersected with dispatcher policy.
    /// Always invalidates old handles; never copies Off or denied entries.
    /// Caller supplies the authoritative current permissions and serializes
    /// this with turn creation. No authorization to invoke or auto-approval.
    pub fn sync_registry(&mut self, registry: &mut crate::toolset::ToolRegistry,
        permissions: &invocation::dispatcher::Permissions, expected: u64, now: u64)
        -> Result<usize, Error> {
        if registry.scope() != &self.scope { return Err(Error::Denied); }
        registry.disconnect().map_err(|_| Error::Limit)?;
        self.require_revision(expected)?;
        self.observe(now)?;
        let mut selected = Vec::new();
        let mut expiry = u64::MAX;
        for account in self.accounts.values() {
            if now >= account.expires_ms { continue; }
            for (descriptor, mode) in account.tools.values() {
                if *mode == ToolExposureMode::Off
                    || permissions.decide(&self.scope, &descriptor.key, descriptor.action) == crate::Decision::Deny {
                    continue;
                }
                expiry = expiry.min(account.expires_ms);
                selected.push((descriptor.clone(), *mode));
            }
        }
        // A synchronized empty catalog is valid for a tool-free turn, unlike
        // a disconnected registry. It carries no callable handles.
        if selected.is_empty() {
            let expiry = now.checked_add(60_000).ok_or(Error::Limit)?;
            registry.replace(Vec::new(), now, expiry).map_err(|_| Error::Invalid)?;
            return Ok(0);
        }
        let count = selected.len();
        let result = (|| {
            registry.replace(selected.iter().map(|(d, _)| d.clone()).collect(), now, expiry)
                .map_err(|_| Error::Invalid)?;
            for (descriptor, mode) in selected {
                registry.select(&descriptor.key, mode, now).map_err(|_| Error::Invalid)?;
            }
            Ok(count)
        })();
        if result.is_err() { registry.disconnect().map_err(|_| Error::Limit)?; }
        result
    }
}

impl Exposure { pub fn descriptor(&self)->&ToolDescriptor { &self.descriptor } }
