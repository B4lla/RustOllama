//! Account-level presentation and atomic, reviewed tool exposure settings.
//! The existing manager remains the single source of live observations.
//! Upper-scope grants and current invocation policy remain authoritative.
use super::{AccountKey, Binding, ConnectorManager, Error, Health, Manifest};
use crate::{
    Action, Approval, Decision, Policy, Request,
    toolset::{ToolDescriptor, ToolExposureMode, ToolKey},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
type Hash = [u8; 32];
type Result<T> = std::result::Result<T, Error>;
const REVIEW_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSetting {
    pub descriptor: ToolDescriptor,
    pub mode: ToolExposureMode,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSettings {
    pub binding: Binding,
    pub expires_ms: u64,
    pub health: Health,
    pub tools: Vec<ToolSetting>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorSettings {
    pub manifest: Manifest,
    pub accounts: Vec<AccountSettings>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub revision: u64,
    pub observed_ms: u64,
    pub connectors: Vec<ConnectorSettings>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub key: ToolKey,
    pub schema: Hash,
    pub mode: ToolExposureMode,
}
pub struct Review {
    epoch: Hash,
    revision: u64,
    binding: Binding,
    previous: Vec<ToolSetting>,
    next: Vec<ToolSetting>,
    issued: u64,
    expires: u64,
    request: Request,
}
impl Review {
    pub fn previous(&self) -> &[ToolSetting] {
        &self.previous
    }
    pub fn requested(&self) -> &[ToolSetting] {
        &self.next
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
    pub fn approve(&self, policy: &Policy, now: u64, confirmed: bool) -> Result<Approval> {
        if !confirmed
            || now < self.issued
            || now >= self.expires
            || policy.decide(&self.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        policy
            .approve(&self.request, now, self.expires)
            .map_err(|_| Error::Denied)
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn feed_setting(h: &mut Sha256, t: &ToolSetting) {
    for s in [
        &t.descriptor.key.connector,
        &t.descriptor.key.account,
        &t.descriptor.key.name,
        &t.descriptor.key.version,
        &t.descriptor.description,
    ] {
        field(h, s.as_bytes());
    }
    h.update(t.descriptor.schema_sha256);
    h.update([t.descriptor.action as u8, t.mode as u8]);
}
fn snapshot_account(a: &super::Account, now: u64) -> AccountSettings {
    let health = if now >= a.expires_ms {
        Health::Expired
    } else if a.tools.is_empty() {
        Health::Blocked
    } else if a
        .tools
        .values()
        .any(|(_, mode)| *mode != ToolExposureMode::Off)
    {
        Health::Enabled
    } else {
        Health::Connected
    };
    // Expired account rows expose identity/health only. Stale tool schemas
    // and enabled flags must not be presented as live candidates.
    let tools = if health == Health::Expired {
        Vec::new()
    } else {
        a.tools
            .values()
            .map(|(d, m)| ToolSetting {
                descriptor: d.clone(),
                mode: *m,
            })
            .collect()
    };
    AccountSettings {
        binding: a.binding.clone(),
        expires_ms: a.expires_ms,
        health,
        tools,
    }
}
impl ConnectorManager {
    /// Trusted host calls only for its authenticated exact conversation.
    /// No credentials, endpoints, schema bodies or invocation handles.
    pub fn selection_snapshot(
        &mut self,
        now: u64,
        host_authorized: bool,
    ) -> Result<SelectionSnapshot> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        self.observe(now)?;
        let connectors = self
            .installed
            .values()
            .map(|m| ConnectorSettings {
                manifest: m.clone(),
                accounts: self
                    .accounts
                    .values()
                    .filter(|a| a.binding.key.connector == m.connector)
                    .map(|a| snapshot_account(a, now))
                    .collect(),
            })
            .collect();
        Ok(SelectionSnapshot {
            revision: self.revision,
            observed_ms: now,
            connectors,
        })
    }
    /// Review selected tool changes, or disable all current tools with one
    /// atomic revision. No implicit enabling of unseen/new tools. The
    /// caller must intersect upper grants before review and again at apply.
    pub fn preview_selection(
        &mut self,
        binding: &Binding,
        expected: u64,
        changes: &[Change],
        disable_all: bool,
        nonce: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<Review> {
        if !host_authorized || nonce == [0; 32] || now == 0 {
            return Err(Error::Denied);
        }
        self.observe(now)?;
        if expected != self.revision {
            return Err(Error::Stale);
        }
        if changes.len() > super::MAX_ENTRIES
            || disable_all && !changes.is_empty()
            || !disable_all && changes.is_empty()
        {
            return Err(Error::Invalid);
        }
        let a = self.account(binding, now)?;
        let previous = snapshot_account(a, now).tools;
        let mut next = previous.clone();
        let mut seen = BTreeSet::new();
        if disable_all {
            for t in &mut next {
                t.mode = ToolExposureMode::Off;
            }
        } else {
            for c in changes {
                if !seen.insert(&c.key) {
                    return Err(Error::Duplicate);
                }
                let t = next
                    .iter_mut()
                    .find(|t| t.descriptor.key == c.key)
                    .ok_or(Error::Denied)?;
                if t.descriptor.schema_sha256 != c.schema {
                    return Err(Error::Stale);
                }
                t.mode = c.mode;
            }
        }
        let expires = now
            .checked_add(REVIEW_MS)
            .ok_or(Error::Limit)?
            .min(a.expires_ms);
        let mut h = Sha256::new();
        h.update(b"f17-account-selection-v1");
        h.update(self.epoch);
        for id in [
            self.scope.owner.as_str(),
            self.scope.workspace.as_str(),
            self.scope.project.as_ref().map_or("", |p| p.as_str()),
            self.scope.conversation.as_ref().map_or("", |c| c.as_str()),
            binding.key.connector.as_str(),
            binding.key.account.as_str(),
        ] {
            field(&mut h, id.as_bytes());
        }
        h.update(binding.manifest_sha256);
        h.update(binding.target_sha256);
        h.update([binding.environment as u8]);
        h.update(binding.policy_revision.to_le_bytes());
        h.update(expected.to_le_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        h.update(nonce);
        for items in [&previous, &next] {
            h.update((items.len() as u64).to_le_bytes());
            for t in items {
                feed_setting(&mut h, t);
            }
        }
        let request = Request {
            scope: self.scope.clone(),
            action: Action::Write,
            fingerprint: h.finalize().into(),
        };
        Ok(Review {
            epoch: self.epoch,
            revision: expected,
            binding: binding.clone(),
            previous,
            next,
            issued: now,
            expires,
            request,
        })
    }
    /// Recheck live binding, revision, complete descriptors, approval and
    /// each enabled mode against current upper grants before changing any
    /// tool. The host must hold its grants/connection fence through apply.
    /// Does not authorize a subsequent tools/call.
    pub fn apply_selection(
        &mut self,
        review: Review,
        live: &Binding,
        policy: &Policy,
        approval: Approval,
        now: u64,
        host_authorized: bool,
        mut upper_allows: impl FnMut(&ToolDescriptor, ToolExposureMode) -> bool,
    ) -> Result<u64> {
        if !host_authorized
            || review.epoch != self.epoch
            || review.binding != *live
            || review.request.scope != self.scope
            || policy.decide(&review.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        self.observe(now)?;
        if review.revision != self.revision || now < review.issued || now >= review.expires {
            return Err(Error::Stale);
        }
        let a = self.account(live, now)?;
        if snapshot_account(a, now).tools != review.previous {
            return Err(Error::Stale);
        }
        if review
            .next
            .iter()
            .any(|t| t.mode != ToolExposureMode::Off && !upper_allows(&t.descriptor, t.mode))
        {
            return Err(Error::Denied);
        }
        let auth = policy
            .authorize(&review.request, Some(approval), now)
            .map_err(|_| Error::Denied)?;
        if !auth.matches(&review.request, now) {
            return Err(Error::Denied);
        }
        // Build replacement before touching the manager; no partial apply.
        let tools = review
            .next
            .into_iter()
            .map(|t| (t.descriptor.key.clone(), (t.descriptor, t.mode)))
            .collect();
        self.bump()?;
        let a = self.accounts.get_mut(&live.key).ok_or(Error::Unavailable)?;
        a.tools = tools;
        Ok(self.revision)
    }
    /// Disconnect a known account observation; this removes every exposure
    /// immediately but does NOT revoke a provider token or erase the vault.
    /// Host must independently complete the existing custody/revocation flow.
    pub fn disable_account_exposure(
        &mut self,
        key: &AccountKey,
        expected: u64,
        host_authorized: bool,
    ) -> Result<u64> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        if expected != self.revision {
            return Err(Error::Stale);
        }
        if !self.accounts.contains_key(key) {
            return Err(Error::Missing);
        }
        self.disconnect(key)?;
        Ok(self.revision)
    }
}
