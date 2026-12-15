//! Explicit remote MCP configuration, not publisher verification.
//! No DNS, OAuth, account connection, package execution or grants.
use super::{
    Catalog, Channel, Entry, Error, Hash, Key, MAX_ENTRIES, MAX_TTL, Origin, Risk, Trust,
    entry_digest, field, part,
};
use crate::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub version: String,
    pub endpoint: String,
}
pub struct Review {
    scope: Scope,
    epoch: Hash,
    revision: u64,
    entry: Entry,
    digest: Hash,
    issued: u64,
    expires: u64,
    catalog_expires: u64,
    request: Request,
}
impl Review {
    pub fn entry(&self) -> &Entry {
        &self.entry
    }
    pub fn digest(&self) -> Hash {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn approve(&self, policy: &Policy, now: u64, confirmed: bool) -> Result<Approval, Error> {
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
/// Generate exact metadata for manual endpoint configuration, with an ID
/// separate from curated/Registry providers. Unknown publisher/license are
/// explicit labels, not asserted provenance. Version changes are explicit.
pub fn draft_entry(d: &Draft) -> Result<Entry, Error> {
    if d.id.len() > 96
        || !part(&d.id)
        || !part(&d.version)
        || !super::url(&d.endpoint)
        || !d
            .endpoint
            .strip_prefix("https://")
            .is_some_and(|s| s.contains('/'))
    {
        return Err(Error::Invalid);
    }
    let id = format!("custom-{}", d.id);
    let mut h = Sha256::new();
    h.update(b"f17-custom-remote-manifest-v1");
    for s in [&id, &d.version, &d.endpoint] {
        field(&mut h, s.as_bytes());
    }
    let entry = Entry {
        key: Key {
            id,
            version: d.version.clone(),
        },
        publisher: "Unknown (manual endpoint)".into(),
        license: "Unknown".into(),
        source: Origin::Imported,
        homepage: None,
        endpoint: Some(d.endpoint.clone()),
        channel: Channel::RemoteHttp,
        risk: Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: None,
        manifest_sha256: h.finalize().into(),
        capabilities: Vec::new(),
    };
    entry_digest(&entry)?;
    Ok(entry)
}
/// A new reviewed version only; callers must not reuse a legacy version.
pub fn canonical_draft_entry(d: &Draft) -> Result<Entry, Error> {
    if d.id.contains('.') {
        return Err(Error::Invalid);
    }
    let mut entry = draft_entry(d)?;
    entry.manifest_sha256 = [0; 32];
    super::remote_manifest::seal(entry)
}
impl Catalog {
    /// Separate Ask review for configuring the exact endpoint. This is
    /// distinct from install, DNS, HTTP, OAuth and invocation approvals.
    /// Operator-reviewed metadata never becomes publisher-reviewed.
    pub fn preview_custom_remote(
        &mut self,
        scope: &Scope,
        expected: u64,
        draft: &Draft,
        nonce: Hash,
        now: u64,
        catalog_expires: u64,
        host_authorized: bool,
    ) -> Result<Review, Error> {
        self.check(scope, expected, now)?;
        if !host_authorized || nonce == [0; 32] || now == 0 {
            return Err(Error::Denied);
        }
        if catalog_expires
            .checked_sub(now)
            .is_none_or(|d| d == 0 || d > MAX_TTL)
        {
            return Err(Error::Expired);
        }
        let entry = draft_entry(draft)?;
        if self.entries.contains_key(&entry.key) {
            return Err(Error::Duplicate);
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        // Never refresh an existing catalog by adding a manual endpoint.
        let catalog_expires = if self.entries.is_empty() {
            catalog_expires
        } else {
            self.expires.min(catalog_expires)
        };
        let expires = now
            .checked_add(60_000)
            .ok_or(Error::Capacity)?
            .min(catalog_expires);
        if now >= expires {
            return Err(Error::Expired);
        }
        let digest = entry_digest(&entry)?;
        let mut h = Sha256::new();
        h.update(b"f17-custom-remote-review-v1");
        h.update(self.epoch);
        for id in [
            scope.owner.as_str(),
            scope.workspace.as_str(),
            scope.project.as_ref().map_or("", |p| p.as_str()),
            scope.conversation.as_ref().map_or("", |c| c.as_str()),
        ] {
            field(&mut h, id.as_bytes());
        }
        h.update(expected.to_le_bytes());
        h.update(digest);
        h.update(nonce);
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        h.update(catalog_expires.to_le_bytes());
        let request = Request {
            scope: scope.clone(),
            action: Action::Write,
            fingerprint: h.finalize().into(),
        };
        self.observed = now;
        Ok(Review {
            scope: scope.clone(),
            epoch: self.epoch,
            revision: expected,
            entry,
            digest,
            issued: now,
            expires,
            catalog_expires,
            request,
        })
    }
    pub fn apply_custom_remote(
        &mut self,
        scope: &Scope,
        review: Review,
        policy: &Policy,
        approval: Approval,
        now: u64,
        host_authorized: bool,
    ) -> Result<u64, Error> {
        self.check(scope, review.revision, now)?;
        if !host_authorized
            || review.scope != *scope
            || review.epoch != self.epoch
            || policy.decide(&review.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        if now < review.issued || now >= review.expires {
            return Err(Error::Expired);
        }
        if self.entries.contains_key(&review.entry.key)
            || entry_digest(&review.entry)? != review.digest
        {
            return Err(Error::Stale);
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        let next = self.next()?;
        let auth = policy
            .authorize(&review.request, Some(approval), now)
            .map_err(|_| Error::Denied)?;
        if !auth.matches(&review.request, now) {
            return Err(Error::Denied);
        }
        self.entries.insert(
            review.entry.key.clone(),
            (review.entry, review.digest, Trust::OperatorReviewed),
        );
        self.expires = review.catalog_expires;
        self.observed = now;
        self.revision = next;
        Ok(next)
    }
}
