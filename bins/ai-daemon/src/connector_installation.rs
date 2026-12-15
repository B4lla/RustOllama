//! Trusted foreground orchestration for remote connector metadata.
//! The PR1 extension store owns the durable transaction; this module never
//! creates a second database, executes packages, or silently reconnects.
use crate::operational_policy::Effective;
use ai_tool_broker::{
    Approval, Decision, Request, Scope,
    connector_oauth::custody::Book,
    connectors::ConnectorManager,
    installation_journal::{self as journal, Committed, Head, Plan, Version},
    marketplace_catalog::{self as catalog, Catalog, Key, Operation, RemoteInstallation},
};

#[derive(Debug)]
pub enum Error {
    Denied, Expired, JournalUnavailable, ReconciliationRequired,
    Catalog(catalog::Error), Journal(journal::Error),
}

/// Readback from the authoritative installation, activated revision history
/// and exact CAS/review record. The adapter verifies owner/ACL, digest,
/// permissions and review evidence before returning this object.
pub struct Prepared {
    pub head: Option<Head>,
    pub rollback: Option<Version>,
    pub manifest_ref: String,
    pub permissions: [u8; 32],
    pub review_ref: String,
}

/// A trusted host holds the authenticated scope and exclusive installation
/// fence throughout. The commit implementation MUST compare expected head,
/// append revision/activation and revoke accounts in one SQL transaction,
/// and obtain Committed from verified readback, not a local guess.
/// No caller-provided bool can stand in for consent or a durable commit.
#[allow(async_fn_in_trait)]
pub trait Authority {
    fn current(&mut self, scope: &Scope, settings_revision: u64) -> Option<u64>;
    fn approve(
        &mut self, request: &Request, description: &str, deadline: u64,
    ) -> Result<Approval, Error>;
    async fn prepare(
        &mut self, scope: &Scope, change: &catalog::Change,
    ) -> Result<Prepared, Error>;
    async fn commit(
        &mut self, scope: &Scope, plan: &Plan, now: u64, deadline: u64,
    ) -> Result<Committed, Error>;
    /// Active records only; never use cache or infer publisher trust.
    async fn read_remote_installations(
        &mut self, scope: &Scope,
    ) -> Result<Vec<RemoteInstallation>, Error>;
}

struct Clock { last: u64, deadline: u64, blocked: bool }
impl Clock {
    fn now(&mut self, authority: &mut impl Authority, scope: &Scope, revision: u64) -> Result<u64, Error> {
        if self.blocked { return Err(Error::Expired); }
        match authority.current(scope, revision).filter(|n| *n > 0 && *n >= self.last && *n < self.deadline) {
            Some(n) => { self.last = n; Ok(n) }
            None => { self.blocked = true; Err(Error::Expired) }
        }
    }
}

/// Restore into fresh process-local state. Existing sessions are not resumed.
pub async fn restore(
    catalog: &mut Catalog, manager: &mut ConnectorManager, scope: &Scope,
    expected: u64, effective: &Effective, deadline: u64, authority: &mut impl Authority,
) -> Result<u64, Error> {
    if manager.scope() != scope { return Err(Error::Denied); }
    let mut time = Clock { last: 0, deadline, blocked: false };
    time.now(authority, scope, effective.revision)?;
    let records = authority.read_remote_installations(scope).await?;
    let now = time.now(authority, scope, effective.revision)?;
    catalog.restore_remote_installations(scope, expected, manager, records, now, true)
        .map_err(Error::Catalog)
}

/// For install/update/rollback/remove: two independent exact approvals
/// before persistence; retire live tokens and tools before dispatch.
/// The authority owns the write-ahead transaction and reconciliation.
pub async fn change_remote(
    catalog: &mut Catalog, manager: &mut ConnectorManager, book: &mut Book,
    scope: &Scope, expected: u64, operation: Operation, key: &Key,
    effective: &Effective, deadline: u64, authority: &mut impl Authority,
) -> Result<u64, Error> {
    if manager.scope() != scope || scope.conversation.is_none() ||
        !effective.restrictions.credential_operations ||
        match operation {
            Operation::Remove => !effective.restrictions.deletion,
            _ => !effective.restrictions.installation,
        }
    { return Err(Error::Denied); }
    let mut time = Clock { last: 0, deadline, blocked: false };
    let now = time.now(authority, scope, effective.revision)?;
    if deadline.checked_sub(now).is_none_or(|n| n == 0 || n > 60_000) {
        return Err(Error::Expired);
    }
    let change = catalog.prepare_fresh(scope, expected, operation, key, now)
        .map_err(Error::Catalog)?;
    if change.entry().is_some_and(|e| e.channel != catalog::Channel::RemoteHttp) {
        return Err(Error::Denied);
    }
    // Durable remote installs require an actual content-addressed manifest.
    // Legacy logical digests must be explicitly re-reviewed, never rewritten.
    if let Some(entry) = change.entry() {
        catalog::remote_manifest::bytes(entry).map_err(Error::Catalog)?;
    }
    let prepared = authority.prepare(scope, &change).await?;
    let now = time.now(authority, scope, effective.revision)?;
    let plan = Plan::prepare(scope, &change, prepared.head, prepared.rollback,
        &prepared.manifest_ref, prepared.permissions, &prepared.review_ref, false)
        .map_err(Error::Journal)?;
    let description = format!(
        "{:?} remote connector {} from {:?} to {:?}; existing account authorizations will be retired locally",
        operation, key.id, change.previous().map(|p| &p.key.version),
        change.next().map(|p| &p.key.version),
    );
    let policy = &effective.policy;
    if policy.decide(change.request()) != Decision::Ask {
        return Err(Error::Denied);
    }
    let approval = authority.approve(change.request(), &description, deadline)?;
    let now = time.now(authority, scope, effective.revision)?;
    let authorized = catalog.authorize_remote(scope, change, manager, policy, approval, now, deadline)
        .map_err(Error::Catalog)?;
    let request = journal::journal_request(scope, &plan).map_err(Error::Journal)?;
    if policy.decide(&request) != Decision::Ask {
        return Err(Error::Denied);
    }
    let description = format!(
        "Commit reviewed installation {:?} for {}; expected revision {}, activation {}, target {:?}; revoke account metadata",
        operation, plan.step().installation, plan.step().expected_revision,
        plan.step().expected_activation, plan.step().target_revision,
    );
    let approval = authority.approve(&request, &description, deadline)?;
    if approval.expires_ms()<deadline{return Err(Error::Expired);}
    let now = time.now(authority, scope, effective.revision)?;
    // Revalidate the exact catalog/manager state again before durable dispatch.
    catalog.check_authorized_remote(scope, &authorized, manager, now).map_err(Error::Catalog)?;
    plan.authorize_commit(scope, policy, approval, now).map_err(Error::Journal)?;
    book.invalidate_connector(manager, &key.id, now, true).map_err(|_| Error::Denied)?;
    let result = async {
        let now = time.now(authority, scope, effective.revision)?;
        let remaining = deadline.checked_sub(now).ok_or(Error::Expired)?;
        let committed = tokio::time::timeout(std::time::Duration::from_millis(remaining),
            authority.commit(scope, &plan, now, deadline))
            .await.map_err(|_| Error::ReconciliationRequired)??;
        let now = time.now(authority, scope, effective.revision)?;
        let receipt = plan.confirm(scope, committed, true).map_err(Error::Journal)?;
        catalog.project_remote(scope, authorized, manager, receipt, now)
            .map_err(Error::Catalog)
    }.await;
    match result {
        Ok(revision) => Ok(revision),
        Err(_) => {
            // No rollback/replay after a potentially committed transaction.
            // Remove stale local installation metadata as well as tokens;
            // this instance cannot reconnect the old manifest. Rebuild from
            // the authoritative inventory under a new manager epoch.
            manager.uninstall(&key.id).map_err(|_| Error::ReconciliationRequired)?;
            Err(Error::ReconciliationRequired)
        }
    }
}


/// Concrete transaction adapter for an Authority implementation. The
/// authenticated host must verify CAS bytes, review and account fences
/// before calling; F01's existing migration is required. No runtime DDL.
pub async fn commit_f01(
    db: &mut ai_persistence::Instance, uid: u32, scope: &Scope,
    plan: &Plan, now: u64,
) -> Result<Committed, Error> {
    use ai_persistence::{PreferenceScope, remote_installation as store};
    journal::journal_request(scope, plan).map_err(Error::Journal)?;
    if scope.conversation.is_none(){return Err(Error::Denied);}
    let preference = match &scope.project {
        Some(id) => PreferenceScope::Project(id.clone()),
        None => PreferenceScope::Workspace(scope.workspace.clone()),
    };
    let step = plan.step();
    let revision = |v: &Version| store::Revision {
        number: v.revision, version: v.installed.key.version.clone(),
        manifest_hash: v.installed.manifest,
    };
    let expected = plan.prior().map(|h| store::Head {
        revision: h.revision, activation: h.activation,
        active: h.active.as_ref().map(revision), retired: h.retired,
    });
    let target = match (&step.next, step.target_revision) {
        (Some(i), Some(number)) => Some(store::Revision {
            number, version: i.key.version.clone(), manifest_hash: i.manifest,
        }),
        (None, None) => None,
        _ => return Err(Error::Denied),
    };
    let command = store::Step {
        installation: step.installation.clone(),
        operation: match step.operation {
            Operation::Install => store::Operation::Install,
            Operation::Update => store::Operation::Update,
            Operation::Rollback => store::Operation::Rollback,
            Operation::Remove => store::Operation::Remove,
        },
        expected, target, manifest_ref: step.manifest_ref.clone(),
        permissions: step.permissions, review_ref: step.review_ref.clone(),
        fingerprint: step.fingerprint,
    };
    let committed = db.commit_remote_installation(uid, scope.owner.as_str(), &preference, &command, now)
        .await.map_err(|_| Error::JournalUnavailable)?;
    if committed.head.active != command.target || !committed.accounts_revoked {
        return Err(Error::ReconciliationRequired);
    }
    let active = match (committed.head.active, &step.next) {
        (Some(r), Some(i)) => Some(Version { revision: r.number, installed: i.clone() }),
        (None, None) => None,
        _ => return Err(Error::ReconciliationRequired),
    };
    Ok(Committed {
        step: step.fingerprint,
        head: Head {
            installation: step.installation.clone(), revision: committed.head.revision,
            activation: committed.head.activation, active, retired: committed.head.retired,
        },
        evidence: committed.evidence, accounts_revoked: committed.accounts_revoked,
    })
}


/// CAS and review verification is supplied by the authenticated installation
/// host, never by the catalog cache. The implementation must resolve the exact
/// scoped CAS ref, rehash its bytes against revision.manifest_hash and verify
/// that the reviewed Entry, permission digest and review record are bound to
/// those bytes. The exclusive installation fence must remain held throughout.
#[allow(async_fn_in_trait)]
pub trait InventoryAuthority {
    fn current(&mut self, scope: &Scope, settings_revision: u64) -> Option<u64>;
    async fn verified_entry(
        &mut self, scope: &Scope, installation: &str,
        record: &ai_persistence::remote_installation::ReviewedRevision,
    ) -> Result<catalog::Entry, Error>;
}

fn installed_from_entry(
    installation: &str,
    record: &ai_persistence::remote_installation::ReviewedRevision,
    entry: &catalog::Entry,
) -> Result<catalog::Installed, Error> {
    if entry.key.id != installation || entry.key.version != record.revision.version
        || entry.manifest_sha256 != record.revision.manifest_hash
        || entry.channel != catalog::Channel::RemoteHttp
    {
        return Err(Error::Denied);
    }
    Ok(catalog::Installed {
        key: entry.key.clone(),
        digest: catalog::entry_digest(entry).map_err(Error::Catalog)?,
        manifest: record.revision.manifest_hash,
    })
}

/// Concrete F01 readback adapter. All records must verify before returning
/// any result, with a second transactional read to detect changed heads.
/// Only remote records are supported by this adapter: a local package in
/// this exact scope requires a separate verified local-package inventory.
/// The caller must still hold the host fence through catalog projection.
pub async fn read_remote_f01(
    db: &ai_persistence::Instance, uid: u32, scope: &Scope,
    settings_revision: u64, deadline: u64, authority: &mut impl InventoryAuthority,
) -> Result<Vec<RemoteInstallation>, Error> {
    use ai_persistence::PreferenceScope;
    let preference = match &scope.project {
        Some(id) => PreferenceScope::Project(id.clone()),
        None => PreferenceScope::Workspace(scope.workspace.clone()),
    };
    let mut last = 0;
    fn tick(
        authority: &mut impl InventoryAuthority, scope: &Scope, settings_revision: u64,
        last: &mut u64, deadline: u64,
    ) -> Result<u64, Error> {
        let now = authority.current(scope, settings_revision)
            .filter(|n| *n > 0 && *n >= *last && *n < deadline)
            .ok_or(Error::Expired)?;
        *last = now;
        Ok(now)
    }
    let now = tick(authority, scope, settings_revision, &mut last, deadline)?;
    let budget = deadline.checked_sub(now).filter(|n| *n <= 60_000).ok_or(Error::Expired)?;
    tokio::time::timeout(std::time::Duration::from_millis(budget), async {
        let snapshot = db.remote_installation_inventory(uid, scope.owner.as_str(), &preference, now)
            .await.map_err(|_| Error::JournalUnavailable)?;
        let mut result = Vec::with_capacity(snapshot.len());
        for record in &snapshot {
            tick(authority, scope, settings_revision, &mut last, deadline)?;
            let entry = authority.verified_entry(scope, &record.installation, &record.active).await?;
            tick(authority, scope, settings_revision, &mut last, deadline)?;
            let installed = installed_from_entry(&record.installation, &record.active, &entry)?;
            let mut history = Vec::new();
            let mut keys = std::collections::BTreeSet::new();
            for old in &record.history {
                tick(authority, scope, settings_revision, &mut last, deadline)?;
                let prior = authority.verified_entry(scope, &record.installation, old).await?;
                tick(authority, scope, settings_revision, &mut last, deadline)?;
                let prior = installed_from_entry(&record.installation, old, &prior)?;
                // Catalog rollback addresses a version label, not a
                // revision number. Refuse ambiguous label histories.
                if prior.key == installed.key || !keys.insert(prior.key.clone()) {
                    return Err(Error::ReconciliationRequired);
                }
                history.push(prior);
            }
            result.push(RemoteInstallation {
                head: Head {
                    installation: record.installation.clone(),
                    revision: record.head.revision, activation: record.head.activation,
                    active: Some(Version { revision: record.active.revision.number, installed }),
                    retired: false,
                },
                entry, history,
            });
        }
        let now = tick(authority, scope, settings_revision, &mut last, deadline)?;
        let current = db.remote_installation_inventory(uid, scope.owner.as_str(), &preference, now)
            .await.map_err(|_| Error::JournalUnavailable)?;
        tick(authority, scope, settings_revision, &mut last, deadline)?;
        if snapshot != current { return Err(Error::ReconciliationRequired); }
        Ok(result)
    }).await.map_err(|_| Error::Expired)?
}


/// Narrow bridge to the authenticated host's physical CAS reader and review
/// journal. The CAS reader must enforce owner/UID/scope, exact artifact ref,
/// and a bounded read. No paths or credentials come from the connector.
#[allow(async_fn_in_trait)]
pub trait ManifestHost {
    fn current(&mut self, scope: &Scope, settings_revision: u64) -> Option<u64>;
    async fn read_artifact(
        &mut self, scope: &Scope, uid: u32, manifest_ref: &str,
        hash: [u8; 32], max_bytes: usize,
    ) -> Result<Vec<u8>, Error>;
    /// Check the exact durable review against identity, digest, manifest,
    /// permission digest, revision and time. No cached publisher claim.
    async fn verify_review(
        &mut self, scope: &Scope, installation: &str,
        record: &ai_persistence::remote_installation::ReviewedRevision,
        entry_digest: [u8; 32],
    ) -> Result<(), Error>;
}

pub struct VerifiedInventory<'a, H> {
    uid: u32,
    host: &'a mut H,
    last: u64,
    blocked: bool,
}

impl<H: ManifestHost> InventoryAuthority for VerifiedInventory<'_, H> {
    fn current(&mut self, scope: &Scope, settings_revision: u64) -> Option<u64> {
        if self.blocked { return None; }
        match self.host.current(scope, settings_revision).filter(|n| *n > 0 && *n >= self.last) {
            Some(n) => { self.last = n; Some(n) }
            None => { self.blocked = true; None }
        }
    }
    async fn verified_entry(
        &mut self, scope: &Scope, installation: &str,
        record: &ai_persistence::remote_installation::ReviewedRevision,
    ) -> Result<catalog::Entry, Error> {
        let raw = self.host.read_artifact(scope, self.uid, &record.manifest_ref,
            record.revision.manifest_hash, catalog::remote_manifest::MAX_BYTES).await?;
        let entry = catalog::remote_manifest::decode(&raw, record.revision.manifest_hash)
            .map_err(Error::Catalog)?;
        let installed = installed_from_entry(installation, record, &entry)?;
        self.host.verify_review(scope, installation, record, installed.digest).await?;
        Ok(entry)
    }
}

/// Direct recovery consumer for the daemon, using the F01 transaction
/// adapter and canonical manifest verifier rather than the cache. The
/// authenticated host must hold the installation fence until projection.
pub async fn restore_f01(
    db: &ai_persistence::Instance, uid: u32, catalog: &mut Catalog,
    manager: &mut ConnectorManager, scope: &Scope, expected: u64,
    effective: &Effective, deadline: u64, host: &mut impl ManifestHost,
) -> Result<u64, Error> {
    if manager.scope() != scope { return Err(Error::Denied); }
    let mut verifier = VerifiedInventory { uid, host, last: 0, blocked: false };
    let records = read_remote_f01(db, uid, scope, effective.revision, deadline, &mut verifier).await?;
    let now = verifier.current(scope, effective.revision)
        .filter(|n| *n > 0 && *n < deadline).ok_or(Error::Expired)?;
    catalog.restore_remote_installations(scope, expected, manager, records, now, true)
        .map_err(Error::Catalog)
}
