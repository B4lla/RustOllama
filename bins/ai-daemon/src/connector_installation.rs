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
