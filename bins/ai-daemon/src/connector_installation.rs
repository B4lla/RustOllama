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
    /// Read-only preparation: reserve an inert review identifier and resolve
    /// prior metadata. Never write CAS or activate before both approvals.
    async fn prepare(
        &mut self, scope: &Scope, change: &catalog::Change,
    ) -> Result<Prepared, Error>;
    /// Called only after both exact approvals. Install/update may publish
    /// the specified immutable artifact using F01 CAS; rollback may only
    /// read the existing reference. Return physically verified bytes, not
    /// the supplied buffer or a cache hit. No activation/credential effect.
    /// Hosts without physical CAS integration fail closed.
    async fn stage_manifest(
        &mut self, _scope: &Scope, _stage: &ManifestStage, _now: u64, _deadline: u64,
    ) -> Result<Vec<u8>, Error> { Err(Error::JournalUnavailable) }
    /// Mandatory restrictive barrier before activation/retirement. The
    /// host must drain all in-flight connector effects (including other
    /// conversations and provider-broker handles), retain exact OS locators,
    /// quarantine durable custody, and keep the fence through commit.
    /// Even a fresh install needs evidence that no residual effects remain.
    /// Missing integration fails closed, not "no accounts".
    async fn fence_credentials(
        &mut self,_scope:&Scope,_plan:&Plan,_now:u64,_deadline:u64,
    )->Result<(),Error>{Err(Error::JournalUnavailable)}
    async fn commit(
        &mut self, scope: &Scope, plan: &Plan, now: u64, deadline: u64,
    ) -> Result<Committed, Error>;
    /// Active records only; never use cache or infer publisher trust.
    async fn read_remote_installations(
        &mut self, scope: &Scope,
    ) -> Result<Vec<RemoteInstallation>, Error>;
}

/// Exact, bounded artifact work derived from the reviewed journal plan.
pub struct ManifestStage {
    operation: Operation,
    reference: String,
    hash: [u8; 32],
    bytes: Vec<u8>,
    fingerprint: [u8; 32],
}
impl ManifestStage {
    fn from_plan(plan: &Plan) -> Result<Option<Self>, Error> {
        let step = plan.step();
        match (step.operation, plan.entry(), &step.next) {
            (Operation::Remove, None, None) if step.manifest_ref.is_empty() => Ok(None),
            (operation @ (Operation::Install | Operation::Update | Operation::Rollback), Some(entry), Some(next)) => {
                let bytes = catalog::remote_manifest::bytes(entry).map_err(Error::Catalog)?;
                if matches!(operation,Operation::Install|Operation::Update)
                    &&step.manifest_ref!=catalog::remote_manifest::reference(entry).map_err(Error::Catalog)?{
                    return Err(Error::Denied);
                }
                if entry.key != next.key || entry.manifest_sha256 != next.manifest
                    || catalog::entry_digest(entry).map_err(Error::Catalog)? != next.digest
                    || step.manifest_ref.is_empty() || step.manifest_ref.len() > 128
                    || !step.manifest_ref.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                { return Err(Error::Denied); }
                Ok(Some(Self { operation, reference: step.manifest_ref.clone(),
                    hash: next.manifest, bytes, fingerprint: step.fingerprint }))
            }
            _ => Err(Error::Denied),
        }
    }
    pub fn operation(&self) -> Operation { self.operation }
    pub fn reference(&self) -> &str { &self.reference }
    pub fn hash(&self) -> [u8; 32] { self.hash }
    pub fn bytes(&self) -> &[u8] { &self.bytes }
    pub fn fingerprint(&self) -> [u8; 32] { self.fingerprint }
    fn check_readback(&self, raw: &[u8]) -> Result<(), Error> {
        if raw != self.bytes.as_slice() { return Err(Error::ReconciliationRequired); }
        catalog::remote_manifest::decode(raw, self.hash).map_err(Error::Catalog)?;
        Ok(())
    }
}

struct Clock { last: u64, deadline: u64, blocked: bool, wall: tokio::time::Instant }
impl Clock {
    fn new(deadline:u64)->Self{
        Self{last:0,deadline,blocked:false,wall:tokio::time::Instant::now()+std::time::Duration::from_secs(60)}
    }
    fn now(&mut self, authority: &mut impl Authority, scope: &Scope, revision: u64) -> Result<u64, Error> {
        if self.blocked||tokio::time::Instant::now()>=self.wall {
            self.blocked=true;return Err(Error::Expired);
        }
        match authority.current(scope, revision).filter(|n| *n > 0 && *n >= self.last && *n < self.deadline) {
            Some(n) => {
                if self.last==0{
                    let budget=self.deadline.checked_sub(n).filter(|v|*v<=60_000).ok_or(Error::Expired)?;
                    self.wall=self.wall.min(tokio::time::Instant::now()+std::time::Duration::from_millis(budget));
                }
                self.last = n;
                if tokio::time::Instant::now()>=self.wall{self.blocked=true;return Err(Error::Expired);}
                Ok(n)
            }
            None => { self.blocked = true; Err(Error::Expired) }
        }
    }
    fn narrow(&mut self,deadline:u64,now:u64)->Result<(),Error>{
        self.deadline=self.deadline.min(deadline);
        let budget=self.deadline.checked_sub(now).filter(|n|*n>0).ok_or(Error::Expired)?;
        self.wall=self.wall.min(tokio::time::Instant::now()+std::time::Duration::from_millis(budget));
        Ok(())
    }
    fn until(&self,now:u64)->Result<tokio::time::Instant,Error>{
        let remaining=self.deadline.checked_sub(now).filter(|n|*n>0).ok_or(Error::Expired)?;
        let current=tokio::time::Instant::now();
        let limit=self.wall.min(current+std::time::Duration::from_millis(remaining));
        if self.blocked||current>=limit{return Err(Error::Expired);}
        Ok(limit)
    }
}

/// Restore into fresh process-local state. Existing sessions are not resumed.
pub async fn restore(
    catalog: &mut Catalog, manager: &mut ConnectorManager, scope: &Scope,
    expected: u64, effective: &Effective, deadline: u64, authority: &mut impl Authority,
) -> Result<u64, Error> {
    if manager.scope() != scope { return Err(Error::Denied); }
    let mut time = Clock::new(deadline);
    let now = time.now(authority, scope, effective.revision)?;
    let records = tokio::time::timeout_at(time.until(now)?,
        authority.read_remote_installations(scope)).await.map_err(|_| Error::Expired)??;
    let now = time.now(authority, scope, effective.revision)?;
    catalog.restore_remote_installations(scope, expected, manager, records, now, true)
        .map_err(Error::Catalog)
}

/// Restore operator review for an exact previously saved custom endpoint,
/// then consume the same installation transaction as any other connector.
/// Call with the live catalog and manager restored under the authority fence.
/// Does not persist trust, connect an account or authorize network access.
pub async fn install_saved_custom(
    catalog:&mut Catalog,manager:&mut ConnectorManager,book:&mut Book,
    scope:&Scope,expected:u64,operation:Operation,draft:&catalog::custom::Draft,
    effective:&Effective,deadline:u64,authority:&mut impl Authority,
)->Result<u64,Error>{
    if !matches!(operation,Operation::Install|Operation::Update|Operation::Rollback)
        ||manager.scope()!=scope||scope.conversation.is_none()
        ||!effective.restrictions.filesystem_writes||!effective.restrictions.installation
        ||!effective.restrictions.credential_operations{return Err(Error::Denied);}
    let mut time=Clock::new(deadline);
    let now=time.now(authority,scope,effective.revision)?;
    if deadline.checked_sub(now).is_none_or(|n|n==0||n>60_000){return Err(Error::Expired);}
    let mut nonce=[0;32];
    // Use existing catalog-generated secure randomness via the broker.
    catalog::custom::fresh_nonce(&mut nonce).map_err(Error::Catalog)?;
    let review=catalog.preview_saved_custom(scope,expected,draft,nonce,now,true).map_err(Error::Catalog)?;
    let key=review.entry().key.clone();
    let review_deadline=deadline.min(review.expires_ms());
    if effective.policy.decide(review.request())!=Decision::Ask{return Err(Error::Denied);}
    let description=format!("Re-review exact saved manual MCP {:?}@{:?}, endpoint {:?}; no publisher verification",
        key.id,key.version,review.entry().endpoint);
    let approval=authority.approve(review.request(),&description,review_deadline)?;
    let now=time.now(authority,scope,effective.revision)?;
    if now>=review_deadline{return Err(Error::Expired);}
    let revision=catalog.apply_custom_remote(scope,review,&effective.policy,approval,now,true).map_err(Error::Catalog)?;
    // Separate installation and journal approvals, with the original
    // monotonic operation deadline retained across the re-review.
    change_remote_inner(catalog,manager,book,scope,revision,operation,&key,effective,time,authority).await
}

/// For install/update/rollback/remove: two independent exact approvals
/// before persistence; retire live tokens and tools before dispatch.
/// The authority owns the write-ahead transaction and reconciliation.
pub async fn change_remote(
    catalog: &mut Catalog, manager: &mut ConnectorManager, book: &mut Book,
    scope: &Scope, expected: u64, operation: Operation, key: &Key,
    effective: &Effective, deadline: u64, authority: &mut impl Authority,
) -> Result<u64, Error> {
    change_remote_inner(catalog,manager,book,scope,expected,operation,key,effective,Clock::new(deadline),authority).await
}
async fn change_remote_inner(
    catalog:&mut Catalog,manager:&mut ConnectorManager,book:&mut Book,
    scope:&Scope,expected:u64,operation:Operation,key:&Key,
    effective:&Effective,mut time:Clock,authority:&mut impl Authority,
)->Result<u64,Error>{
    if manager.scope() != scope || scope.conversation.is_none() ||
        !effective.restrictions.credential_operations ||
        match operation {
            Operation::Remove => !effective.restrictions.deletion,
            _ => !effective.restrictions.installation,
        }
    { return Err(Error::Denied); }
    let now = time.now(authority, scope, effective.revision)?;
    // Durable rollback resolves the previous activated manifest from the
    // journal, never from a fresh search or operator-trusted cache card.
    let deadline=match operation{
        Operation::Remove=>time.deadline,
        Operation::Rollback=>time.deadline.min(catalog.journal_rollback_expiry(scope,expected,key,now)
            .map_err(Error::Catalog)?.unwrap_or(time.deadline)),
        _=>time.deadline.min(catalog.expires_ms()),
    };
    time.narrow(deadline,now)?;
    let change=if operation==Operation::Rollback{
        catalog.prepare_journal_rollback_fresh(scope,expected,key,now)
    }else{
        catalog.prepare_fresh(scope,expected,operation,key,now)
    }.map_err(Error::Catalog)?;
    if change.entry().is_some_and(|e| e.channel != catalog::Channel::RemoteHttp) {
        return Err(Error::Denied);
    }
    // Durable remote installs require an actual content-addressed manifest.
    // Legacy logical digests must be explicitly re-reviewed, never rewritten.
    if let Some(entry) = change.entry() {
        catalog::remote_manifest::bytes(entry).map_err(Error::Catalog)?;
    }
    let now = time.now(authority, scope, effective.revision)?;
    let prepared = tokio::time::timeout_at(time.until(now)?,
        authority.prepare(scope, &change)).await.map_err(|_| Error::Expired)??;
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
    let deadline=deadline.min(approval.expires_ms());
    let now = time.now(authority, scope, effective.revision)?;
    time.narrow(deadline,now)?;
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
    let deadline=deadline.min(approval.expires_ms());
    let now = time.now(authority, scope, effective.revision)?;
    time.narrow(deadline,now)?;
    // Revalidate the exact catalog/manager state again before durable dispatch.
    catalog.check_authorized_remote(scope, &authorized, manager, now).map_err(Error::Catalog)?;
    plan.authorize_commit(scope, policy, approval, now).map_err(Error::Journal)?;
    // A CAS stage is an effect too. Dispatch only after both approvals,
    // verify actual readback and revalidate the fence before activation.
    if let Some(stage) = ManifestStage::from_plan(&plan)? {
        let now = time.now(authority, scope, effective.revision)?;
        let raw = tokio::time::timeout_at(time.until(now)?,
            authority.stage_manifest(scope, &stage, now, deadline))
            .await.map_err(|_| Error::ReconciliationRequired)??;
        stage.check_readback(&raw)?;
    }
    let now = time.now(authority, scope, effective.revision)?;
    catalog.check_authorized_remote(scope, &authorized, manager, now).map_err(Error::Catalog)?;
    book.invalidate_connector(manager, &key.id, now, true).map_err(|_| Error::Denied)?;
    let result = async {
        let now = time.now(authority, scope, effective.revision)?;
        tokio::time::timeout_at(time.until(now)?,authority.fence_credentials(scope,&plan,now,deadline))
            .await.map_err(|_|Error::ReconciliationRequired)??;
        let now = time.now(authority, scope, effective.revision)?;
        catalog.check_authorized_remote(scope,&authorized,manager,now).map_err(Error::Catalog)?;
        let committed = tokio::time::timeout_at(time.until(now)?,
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


/// New immutable revision metadata supplied by the trusted review host.
    /// No grant, CAS write, or persisted review is created by this struct.
pub struct NewRevisionReview{
    pub permissions:[u8;32],pub review_ref:String,
}
/// Derive the exact journal plan inputs from existing F01 metadata, not
/// from the marketplace cache or a caller-provided active revision number.
/// The authenticated host must hold the fence and independently attest
/// the proposed permissions/review reference for install and update.
/// Rollback reuses the previously activated revision's review metadata.
/// Removal requires its own live review reference and permission digest.
pub async fn prepare_f01(
    db:&ai_persistence::Instance,uid:u32,scope:&Scope,
    session:&ai_persistence::remote_tool_preferences::SessionScope,
    change:&catalog::Change,new_review:Option<NewRevisionReview>,
    settings_revision:u64,deadline:u64,authority:&mut impl InventoryAuthority,
)->Result<Prepared,Error>{
    use ai_persistence::PreferenceScope;
    if change.request().scope!=*scope||scope.workspace!=session.workspace||scope.project!=session.project
        ||scope.conversation.as_ref()!=Some(&session.conversation){return Err(Error::Denied);}
    let preference=match &scope.project{
        Some(id)=>PreferenceScope::Project(id.clone()),
        None=>PreferenceScope::Workspace(scope.workspace.clone()),
    };
    let id=&change.previous().or(change.next()).ok_or(Error::Denied)?.key.id;
    let now=authority.current(scope,settings_revision).filter(|n|*n>0&&*n<deadline).ok_or(Error::Expired)?;
    let duration=deadline.checked_sub(now).filter(|n|*n<=60_000).ok_or(Error::Expired)?;
    let wall=tokio::time::Instant::now()+std::time::Duration::from_millis(duration);
    tokio::time::timeout_at(wall,async{
        db.verify_marketplace_session(uid,scope.owner.as_str(),session).await.map_err(|_|Error::Denied)?;
        let prior=db.remote_installation_record(uid,scope.owner.as_str(),&preference,id,now)
            .await.map_err(|_|Error::JournalUnavailable)?;
        let mut last=now;
        fn tick(authority:&mut impl InventoryAuthority,scope:&Scope,settings_revision:u64,
            deadline:u64,wall:tokio::time::Instant,last:&mut u64)->Result<u64,Error>{
            let next=authority.current(scope,settings_revision)
                .filter(|n|*n>=*last&&*n<deadline).ok_or(Error::Expired)?;
            if tokio::time::Instant::now()>=wall{return Err(Error::Expired);}
            *last=next;Ok(next)
        }
        let head=if let Some(r)=&prior{
            tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
            let entry=authority.verified_entry(scope,id,&r.active).await?;
            tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
            let installed=installed_from_entry(id,&r.active,&entry)?;
            if change.previous()!=Some(&installed){return Err(Error::ReconciliationRequired);}
            Some(Head{installation:id.clone(),revision:r.head.revision,activation:r.head.activation,
                active:Some(Version{revision:r.active.revision.number,installed}),retired:false})
        }else{
            if change.previous().is_some(){return Err(Error::ReconciliationRequired);}
            None
        };
        let prepared=match change.operation(){
            Operation::Install|Operation::Update=>{
                if (change.operation()==Operation::Install)!=head.is_none(){return Err(Error::Denied);}
                let entry=change.entry().ok_or(Error::Denied)?;
                let review=new_review.ok_or(Error::Denied)?;
                Prepared{head,rollback:None,manifest_ref:catalog::remote_manifest::reference(entry).map_err(Error::Catalog)?,
                    permissions:review.permissions,review_ref:review.review_ref}
            },
            Operation::Rollback=>{
                if new_review.is_some(){return Err(Error::Denied);}
                let target=change.next().ok_or(Error::Denied)?;
                let old=prior.as_ref().and_then(|r|r.history.iter().find(|old|
                    old.revision.version==target.key.version&&old.revision.manifest_hash==target.manifest))
                    .ok_or(Error::ReconciliationRequired)?;
                tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
                let entry=authority.verified_entry(scope,id,old).await?;
                tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
                let installed=installed_from_entry(id,old,&entry)?;
                if &installed!=target||change.entry()!=Some(&entry){return Err(Error::ReconciliationRequired);}
                Prepared{head,rollback:Some(Version{revision:old.revision.number,installed}),
                    manifest_ref:old.manifest_ref.clone(),permissions:old.permissions,review_ref:old.review_ref.clone()}
            },
            Operation::Remove=>{
                if head.is_none(){return Err(Error::Denied);}
                let review=new_review.ok_or(Error::Denied)?;
                Prepared{head,rollback:None,manifest_ref:String::new(),permissions:review.permissions,review_ref:review.review_ref}
            },
        };
        db.verify_marketplace_session(uid,scope.owner.as_str(),session).await.map_err(|_|Error::Denied)?;
        let at=tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
        let readback=db.remote_installation_record(uid,scope.owner.as_str(),&preference,id,at)
            .await.map_err(|_|Error::JournalUnavailable)?;
        tick(authority,scope,settings_revision,deadline,wall,&mut last)?;
        if readback!=prior{return Err(Error::ReconciliationRequired);}
        // Check full shape now, not after the user approves an impossible
        // change. The caller still consumes both exact approvals later.
        Plan::prepare(scope,change,prepared.head.clone(),prepared.rollback.clone(),
            &prepared.manifest_ref,prepared.permissions,&prepared.review_ref,false).map_err(Error::Journal)?;
        Ok(prepared)
    }).await.map_err(|_|Error::Expired)?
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
        manifest_bytes: ManifestStage::from_plan(plan)?.map(|s| s.bytes().len() as u64),
        permissions: step.permissions, review_ref: step.review_ref.clone(),
        fingerprint: step.fingerprint,
    };
    let committed = db.commit_remote_installation(uid, scope.owner.as_str(), &preference, &command, now)
        .await.map_err(|_| Error::ReconciliationRequired)?;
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
                let historical_entry = authority.verified_entry(scope, &record.installation, old).await?;
                tick(authority, scope, settings_revision, &mut last, deadline)?;
                let prior = installed_from_entry(&record.installation, old, &historical_entry)?;
                // Catalog rollback addresses a version label, not a
                // revision number. Refuse ambiguous label histories.
                if prior.key == installed.key || !keys.insert(prior.key.clone()) {
                    return Err(Error::ReconciliationRequired);
                }
                history.push((prior,historical_entry));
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


#[cfg(test)]
mod manifest_stage_tests {
    use super::*;
    #[test]
    fn readback_is_exact_not_just_claimed() -> Result<(), Error> {
        let entry = catalog::initial::draft("stripe").map_err(Error::Catalog)?;
        let bytes = catalog::remote_manifest::bytes(&entry).map_err(Error::Catalog)?;
        let stage = ManifestStage {
            operation: Operation::Install,
            reference: catalog::remote_manifest::reference(&entry).map_err(Error::Catalog)?,
            hash: entry.manifest_sha256,
            bytes: bytes.clone(),
            fingerprint: [3; 32],
        };
        stage.check_readback(&bytes)?;
        let mut changed = bytes;
        changed.push(b' ');
        assert!(stage.check_readback(&changed).is_err());
        assert!(stage.check_readback(&[]).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod installation_clock_tests{
    use super::*;
    #[test]
    fn shorter_review_never_extends_monotonic_budget(){
        let mut clock=Clock::new(1000);
        let original=clock.wall;
        assert!(clock.narrow(900,100).is_ok());
        let narrowed=clock.wall;
        assert!(narrowed<=original);
        assert!(clock.narrow(999,101).is_ok());
        assert_eq!(clock.deadline,900);
        assert!(clock.wall<=narrowed);
        assert!(clock.narrow(101,101).is_err());
    }
}
