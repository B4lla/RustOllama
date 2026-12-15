//! F01/F18/F14 native Claude account registration and explicit selection.
//! No token custody, login automation, API fallback or terminal scraping.
use ai_domain::{EvidenceId, SessionId};
use ai_persistence::{
    BillingKind, Instance, ProviderAccountDraft, ProviderAccountKey, ProviderKind, StoreError,
};
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId, Scope,
    claude::manual::{
        authorization::Authority,
        native::catalog::{self, Catalog, Selection},
    },
    credential_broker::host::{self, Clock, SystemClock},
    credential_vault::OsStore,
};
use serde::Serialize;

#[derive(Debug)]
pub enum Error {
    Persistence(StoreError),
    Broker(host::Error),
    Catalog(catalog::Error),
    Review,
    ReconciliationRequired,
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Persistence(e)
    }
}
impl From<host::Error> for Error {
    fn from(e: host::Error) -> Self {
        Self::Broker(e)
    }
}
impl From<catalog::Error> for Error {
    fn from(e: catalog::Error) -> Self {
        Self::Catalog(e)
    }
}

/// Persisted F01 epochs and the F18 service use Unix milliseconds.
    /// Native lease expiry continues to use the independently supplied
    /// monotonic session clock. Never compare the two domains.
pub(crate) fn storage_now() -> Result<u64, Error> {
    SystemClock.now_ms().map_err(Error::Broker)
}
fn storage_after(before: u64, now: u64) -> Result<u64, Error> {
    if now < before { Err(Error::Review) } else { Ok(now) }
}
fn draft<A: Authority>(selection: &Selection<A>) -> ProviderAccountDraft {
    ProviderAccountDraft {
        id: selection.account().account.as_str().into(),
        provider: ProviderKind::Claude,
        billing: BillingKind::Subscription,
        vault_ref: Some(selection.registration_ref()),
    }
}
fn key(account: &AccountKey) -> ProviderAccountKey {
    ProviderAccountKey {
        id: account.account.as_str().into(),
        epoch: 1,
    }
}
async fn scoped(db: &Instance, uid: u32, session: &SessionId, scope: &Scope) -> Result<(), Error> {
    let s = db
        .browser_session_scope(uid, session)
        .await?
        .ok_or(Error::Review)?;
    if s.owner != scope.owner
        || s.workspace != scope.workspace
        || Some(&s.project) != scope.project.as_ref()
        || s.conversation != scope.conversation
    {
        return Err(Error::Review);
    }
    Ok(())
}
async fn broker_check<B: OsStore>(
    broker: &mut host::Service<B>,
    account: &AccountKey,
    now: u64,
) -> Result<(), Error> {
    broker_registration_check(broker,account,now,true).await
}
/// Registration can inspect a suspended broker; it never grants dispatch.
async fn broker_registration_check<B:OsStore>(
    broker:&mut host::Service<B>,account:&AccountKey,now:u64,available:bool,
)->Result<(),Error>{
    let inventory=broker.account_inventory(now,account,0).await?;
    if &inventory.account!=account||inventory.revoked||inventory.available!=available||broker.dispatch_held(){
        return Err(Error::Review);
    }
    Ok(())
}
/// Keep F18 stop delivery separate from proof of physical release. Even
/// after an ambiguous broker write attempt registered stop delivery once.
/// The exact account was fenced in F01 before entering this operation.
async fn revoke_broker<B: OsStore>(
    broker: &mut host::Service<B>, account: &AccountKey, now: u64, expected_available: bool,
) -> Result<(), Error> {
    let result = async {
        let inventory = broker.account_inventory(now, account, 0).await
            .map_err(|_| Error::ReconciliationRequired)?;
        if &inventory.account != account {return Err(Error::ReconciliationRequired);}
        if inventory.revoked {Ok(false)} else {
            Ok(!broker.revoke_account(now, account).await
                .map_err(|_| Error::ReconciliationRequired)?.is_empty())
        }
    }.await;
    // Deliver immediately, before any potentially slow readback.
    let delivered = broker.deliver_registered_stops().map_err(|_| Error::ReconciliationRequired);
    let unresolved = result?;
    delivered?;
    let after = broker.account_inventory(now, account, 0).await
        .map_err(|_| Error::ReconciliationRequired)?;
    if &after.account != account || !after.revoked || after.available != expected_available ||
        broker.dispatch_held() || unresolved {
        return Err(Error::ReconciliationRequired);
    }
    Ok(())
}
/// Keep the original format pinned for pre-existing registrations. New
/// registrations use the shared native proof. No upgrade or fallback after
/// the service captures one format.
enum Registration {
    Native([u8; 32]),
    Legacy(ProviderAccountDraft),
}
async fn registration<A: Authority>(
    db: &Instance,
    uid: u32,
    selection: &Selection<A>,
    saved: &ai_persistence::ProviderAccountSummary,
) -> Result<Registration, Error> {
    if saved.key != key(selection.account())
        || !db.is_latest_provider_epoch(uid, &saved.key).await?
        || saved.provider != ProviderKind::Claude
        || saved.billing != BillingKind::Subscription
        || saved.revoked_ms.is_some()
    {
        return Err(Error::Review);
    }
    let proof = selection
        .observation_pin()
        .native_account_proof()
        .map_err(|_| Error::Review)?;
    if db
        .match_native_provider_account(uid, &saved.key, ProviderKind::Claude, proof)
        .await?
        .as_ref()
        == Some(saved)
    {
        return Ok(Registration::Native(proof));
    }
    let d = draft(selection);
    if db
        .matches_provider_registration(uid, &saved.key, &d, saved.bound_ms)
        .await?
    {
        return Ok(Registration::Legacy(d));
    }
    Err(Error::Review)
}
/// Pinned canonical metadata for a single registered service. All fields
/// are private; no client-supplied account/registration substitution.
pub(crate) struct RegisteredBinding {
    uid: u32,
    session: SessionId,
    account: AccountKey,
    scope: Scope,
    registration: Registration,
    bound_ms: u64,
    pin: ai_provider_gateway::claude::manual::authorization::Pin,
}
impl RegisteredBinding {
    pub(crate) fn pin(&self) -> &ai_provider_gateway::claude::manual::authorization::Pin {
        &self.pin
    }
    pub(crate) fn session(&self) -> &SessionId {
        &self.session
    }
    /// Logical chat from the exact scope checked on every metadata review.
    pub(crate) fn conversation(&self)->&ai_domain::ConversationId{
        &self.scope.conversation
    }
    /// Active revocation uses the already pinned account, never an arbitrary
    /// requested ID. Caller has closed admission before this operation.
    pub(crate) async fn revoke<B: OsStore>(
        &self,
        db: &Instance,
        broker: &mut host::Service<B>,
        now: u64,
    ) -> Result<(), Error> {
        let k = key(&self.account);
        if !db.is_latest_provider_epoch(self.uid, &k).await? {
            return Err(Error::Review);
        }
        let saved = db
            .provider_account(self.uid, &k)
            .await?
            .ok_or(Error::Review)?;
        if saved.bound_ms != self.bound_ms
            || saved.bound_ms > now
            || saved.provider != ProviderKind::Claude
            || saved.billing != BillingKind::Subscription
        {
            return Err(Error::Review);
        }
        let matches = match &self.registration {
            Registration::Native(proof) => {
                db.match_native_provider_account(self.uid, &k, ProviderKind::Claude, *proof)
                    .await?
                    .as_ref()
                    == Some(&saved)
            }
            Registration::Legacy(d) => {
                saved.revoked_ms.is_none()
                    && db
                        .matches_provider_registration(self.uid, &k, d, self.bound_ms)
                        .await?
            }
        };
        if !matches {
            return Err(Error::ReconciliationRequired);
        }
        if saved.revoked_ms.is_none() {
            db.revoke_provider_account(self.uid, &k, now)
                .await
                .map_err(|_| Error::ReconciliationRequired)?;
        }
        revoke_broker(broker, &self.account, now, true).await
    }
    pub(crate) async fn verify<B: OsStore>(
        &self,
        db: &Instance,
        broker: &mut host::Service<B>,
        now: u64,
    ) -> Result<(), Error> {
        scoped(db, self.uid, &self.session, &self.scope).await?;
        let account = key(&self.account);
        if !db.is_latest_provider_epoch(self.uid, &account).await? {
            return Err(Error::Review);
        }
        let matches = match &self.registration {
            Registration::Native(proof) => db
                .match_native_provider_account(self.uid, &account, ProviderKind::Claude, *proof)
                .await?
                .is_some_and(|s| s.bound_ms == self.bound_ms && s.revoked_ms.is_none()),
            Registration::Legacy(d) => {
                db.matches_provider_registration(self.uid, &account, d, self.bound_ms)
                    .await?
            }
        };
        if self.bound_ms > now || !matches {
            return Err(Error::Review);
        }
        broker_check(broker, &self.account, now).await
    }
}
/// Canonical metadata only. The current registered owner may list the
/// principal's newest Claude account epochs without reopening the exclusive
/// native profile journal. Never claims a physical login or grants dispatch.
#[derive(Debug, Serialize)]
pub struct RegisteredAccountView {
    pub account: String,
    pub epoch: u64,
    pub subscription: bool,
    pub revoked: bool,
    pub current_epoch_supported: bool,
    pub authorization: &'static str,
}
#[derive(Debug, Serialize)]
pub struct RegisteredAccountPage {
    pub accounts: Vec<RegisteredAccountView>,
    pub next: Option<String>,
}
pub(crate) async fn registered_catalog(
    db: &Instance,
    uid: u32,
    after: Option<&str>,
    limit: u32,
) -> Result<RegisteredAccountPage, Error> {
    let page = db
        .list_latest_provider_accounts(uid, ProviderKind::Claude, after, limit)
        .await?;
    Ok(RegisteredAccountPage {
        accounts: page
            .records
            .into_iter()
            .map(|s| RegisteredAccountView {
                account: s.key.id,
                epoch: s.key.epoch,
                subscription: s.billing == BillingKind::Subscription,
                revoked: s.revoked_ms.is_some(),
                current_epoch_supported: s.key.epoch == 1,
                authorization: "unverified",
            })
            .collect(),
        next: page.next.map(|k| k.id),
    })
}
/// A profile catalogue is not a login catalogue. This projection does not
/// claim authorization, model access, quota, or ability to launch.
#[derive(Debug, Serialize)]
pub struct ProfileView {
    pub account: String,
    pub paths_available: bool,
    pub registered: bool,
    pub revoked: bool,
    pub reconciliation_required: bool,
    pub authorization: &'static str,
}
pub async fn inspect(
    db: &Instance,
    uid: u32,
    catalog: &Catalog,
) -> Result<Vec<ProfileView>, Error> {
    let owner = db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let mut result = Vec::new();
    for p in catalog.status()? {
        if p.account.owner != owner {
            return Err(Error::Review);
        }
        let saved = db.provider_account(uid, &key(&p.account)).await?;
        let matching = saved.as_ref().is_some_and(|s| {
            s.provider == ProviderKind::Claude && s.billing == BillingKind::Subscription
        });
        result.push(ProfileView {
            account: p.account.account.as_str().into(),
            paths_available: p.paths_available,
            registered: matching,
            revoked: saved.as_ref().is_some_and(|s| s.revoked_ms.is_some()),
            reconciliation_required: saved.is_some() && !matching,
            authorization: "unverified",
        });
    }
    // A changed catalogue during the async read is not a valid snapshot.
    let latest = catalog.status()?;
    if latest.len() != result.len()
        || latest.iter().zip(&result).any(|(p, v)| {
            p.account.owner != owner
                || p.account.account.as_str() != v.account
                || p.paths_available != v.paths_available
        })
    {
        return Err(Error::ReconciliationRequired);
    }
    Ok(result)
}
/// Explicit registration only after Catalog::select has verified a real
/// official isolated login through the existing independent authority.
/// The exact generation is stored as an opaque correlation reference, not
/// a native credential. A reused or revoked account ID is never recycled.
pub async fn register<A: Authority, B: OsStore>(
    db:&Instance,uid:u32,session:&SessionId,broker:&mut host::Service<B>,
    selection:&mut Selection<A>,confirmed:bool,clock:impl FnMut()->u64,
)->Result<ProviderAccountKey,Error>{
    register_reviewed(db,uid,session,broker,selection,confirmed,clock,RegistrationMode::Available).await
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum RegistrationMode{Available,Suspended,RecoverSuspended}
impl RegistrationMode{
    fn available(self)->bool{self==Self::Available}
    fn recovery(self)->bool{self==Self::RecoverSuspended}
    fn allows_existing(self,exists:bool)->bool{exists==self.recovery()}
}
/// A suspended registration does not enable the broker, and recovery
/// reads back only an existing exact native proof, without writing F01.
pub(crate) async fn register_suspended<A:Authority,B:OsStore>(
    db:&Instance,uid:u32,session:&SessionId,broker:&mut host::Service<B>,
    selection:&mut Selection<A>,confirmed:bool,clock:impl FnMut()->u64,reconcile:bool,
)->Result<ProviderAccountKey,Error>{
    let mode=if reconcile{RegistrationMode::RecoverSuspended}else{RegistrationMode::Suspended};
    register_reviewed(db,uid,session,broker,selection,confirmed,clock,mode).await
}
#[allow(clippy::too_many_arguments)]
async fn register_reviewed<A:Authority,B:OsStore>(
    db:&Instance,uid:u32,session:&SessionId,broker:&mut host::Service<B>,
    selection:&mut Selection<A>,confirmed:bool,mut clock:impl FnMut()->u64,mode:RegistrationMode,
)->Result<ProviderAccountKey,Error>{
    if !confirmed{return Err(Error::Review);}
    scoped(db,uid,session,selection.scope()).await?;
    if !db.unused_provider_session(uid,session).await?{return Err(Error::Review);}
    selection.revalidate(||Ok(clock()))?;
    let before=storage_now()?;
    broker_registration_check(broker,selection.account(),before,mode.available()).await?;
    let expected=key(selection.account());
    let saved=db.provider_account(uid,&expected).await?;
    if !mode.allows_existing(saved.is_some()){return Err(Error::Review);}
    let proof=selection.observation_pin().native_account_proof().map_err(|_|Error::Review)?;
    if let Some(saved)=saved.as_ref(){
        if saved.provider!=ProviderKind::Claude||saved.billing!=BillingKind::Subscription||
            saved.revoked_ms.is_some()||saved.bound_ms>before||
            !db.is_latest_provider_epoch(uid,&expected).await?||
            db.match_native_provider_account(uid,&expected,ProviderKind::Claude,proof).await?.as_ref()!=Some(saved){
            return Err(Error::Review);
        }
    }
    // Check both domains again before publication. No provider session
    // can be attached by a metadata write.
    scoped(db,uid,session,selection.scope()).await?;
    if !db.unused_provider_session(uid,session).await?||
        db.provider_account(uid,&expected).await?!=saved{return Err(Error::Review);}
    selection.revalidate(||Ok(clock()))?;
    let now=storage_after(before,storage_now()?)?;
    broker_registration_check(broker,selection.account(),now,mode.available()).await?;
    selection.revalidate(||Ok(clock()))?;
    let account=if mode.recovery(){expected.clone()}else{
        db.record_native_provider_account(uid,selection.account().account.as_str(),
            ProviderKind::Claude,0,proof,now).await.map_err(|_|Error::ReconciliationRequired)?
    };
    let readback=db.match_native_provider_account(uid,&account,ProviderKind::Claude,proof)
        .await.map_err(|_|Error::ReconciliationRequired)?;
    if account!=expected||readback.as_ref().is_none_or(|s|s.revoked_ms.is_some()||s.bound_ms>now)||
        (mode.recovery()&&readback!=saved)||
        !db.is_latest_provider_epoch(uid,&account).await.map_err(|_|Error::ReconciliationRequired)?{
        return Err(Error::ReconciliationRequired);
    }
    scoped(db,uid,session,selection.scope()).await.map_err(|_|Error::ReconciliationRequired)?;
    if !db.unused_provider_session(uid,session).await.map_err(|_|Error::ReconciliationRequired)?{
        return Err(Error::ReconciliationRequired);
    }
    selection.revalidate(||Ok(clock())).map_err(|_|Error::ReconciliationRequired)?;
    let at=storage_after(now,storage_now().map_err(|_|Error::ReconciliationRequired)?)
        .map_err(|_|Error::ReconciliationRequired)?;
    broker_registration_check(broker,selection.account(),at,mode.available()).await
        .map_err(|_|Error::ReconciliationRequired)?;
    selection.revalidate(||Ok(clock())).map_err(|_|Error::ReconciliationRequired)?;
    Ok(account)
}
/// Canonical selection preserves the profile/journal lease and the same
/// native authority. Neither F01 nor F18 metadata alone proves login.
pub async fn select_registered<A: Authority, B: OsStore>(
    db: &Instance,
    uid: u32,
    session: &SessionId,
    broker: &mut host::Service<B>,
    mut selection: Selection<A>,
    mut clock: impl FnMut() -> u64,
) -> Result<Selection<A>, Error> {
    scoped(db, uid, session, selection.scope()).await?;
    if !db.unused_provider_session(uid, session).await? {
        return Err(Error::Review);
    }
    selection.revalidate(|| Ok(clock()))?;
    let before = storage_now()?;
    let account = key(selection.account());
    let saved = db
        .provider_account(uid, &account)
        .await?
        .ok_or(Error::Review)?;
    if saved.provider != ProviderKind::Claude
        || saved.billing != BillingKind::Subscription
        || saved.revoked_ms.is_some()
        || saved.bound_ms > before
    {
        return Err(Error::Review);
    }
    registration(db, uid, &selection, &saved).await?;
    broker_check(broker, selection.account(), before).await?;
    selection.revalidate(|| Ok(clock()))?;
    let after = storage_after(before, storage_now()?)?;
    // Re-read canonical registration and scope after broker/native review.
    // A changed epoch, revoked account, or newly occupied session is denied.
    scoped(db, uid, session, selection.scope()).await?;
    if !db.unused_provider_session(uid, session).await?
        || db.provider_account(uid, &account).await?.as_ref() != Some(&saved)
    {
        return Err(Error::Review);
    }
    registration(db, uid, &selection, &saved).await?;
    broker_check(broker, selection.account(), after).await?;
    selection.revalidate(|| Ok(clock()))?;
    Ok(selection)
}

/// Capture the immutable declaration after the initial selection gate.
pub(crate) async fn registered_binding<A: Authority>(
    db: &Instance,
    uid: u32,
    session: &SessionId,
    selection: &Selection<A>,
) -> Result<RegisteredBinding, Error> {
    scoped(db, uid, session, selection.scope()).await?;
    let account = selection.account().clone();
    let saved = db
        .provider_account(uid, &key(&account))
        .await?
        .ok_or(Error::Review)?;
    let registration = registration(db, uid, selection, &saved).await?;
    Ok(RegisteredBinding {
        uid,
        session: session.clone(),
        account,
        scope: selection.scope().clone(),
        registration,
        bound_ms: saved.bound_ms,
        pin: selection.observation_pin(),
    })
}

/// Scoped settings view for a registered account. Paths are taken from the
/// selected trusted target; managed settings are supplied by the local host.
/// The output never includes a path, raw value, token or settings file body.
#[derive(Debug, Serialize)]
pub struct DeclaredSource {
    pub source: &'static str,
    pub presence: &'static str,
    pub prohibited: bool,
    pub findings: Vec<&'static str>,
    pub servers: usize,
    pub model: Option<&'static str>,
    pub effort: Option<&'static str>,
    pub max_effort: Option<&'static str>,
    pub permissions: Option<&'static str>,
    pub declared_model_count: Option<usize>,
    pub has_model_overrides: bool,
    pub has_fallback: bool,
    pub has_model_picker: bool,
}
#[derive(Debug, Serialize)]
pub struct DeclaredSettings {
    pub account: String,
    pub session: String,
    pub observed_ms: u64,
    pub effective_model: Option<String>,
    pub effective_effort: Option<String>,
    pub provenance: &'static str,
    pub sources: Vec<DeclaredSource>,
}
use ai_provider_gateway::claude::manual::config_review as settings;
fn source_label(v: settings::Source) -> &'static str {
    use settings::Source::*;
    match v {
        User => "user",
        Project => "project",
        Local => "local",
        ProjectMcp => "project_mcp",
        Managed => "managed",
        ManagedMcp => "managed_mcp",
    }
}
fn finding_label(v: settings::Finding) -> &'static str {
    use settings::Finding::*;
    match v {
        Hooks => "hooks",
        Mcp => "mcp",
        Stdio => "stdio",
        Remote => "remote",
        UnknownTransport => "unknown_transport",
        Plugins => "plugins",
        AgentsSkills => "agents_skills",
        Permissions => "permissions",
        Sandbox => "sandbox",
        Environment => "environment",
        BillingRouting => "billing_routing",
        ModelContext => "model_context",
        Telemetry => "telemetry",
        Unknown => "unknown",
    }
}
fn model_label(v: settings::ModelAlias) -> &'static str {
    use settings::ModelAlias::*;
    match v {
        Default => "default",
        Sonnet => "sonnet",
        Opus => "opus",
        Haiku => "haiku",
        OpusPlan => "opusplan",
        SonnetLong => "sonnet_long",
        OpusLong => "opus_long",
        Other => "other",
    }
}
fn effort_label(v: settings::Effort) -> &'static str {
    use settings::Effort::*;
    match v {
        Low => "low",
        Medium => "medium",
        High => "high",
        ExtraHigh => "extra_high",
        Max => "max",
        Auto => "auto",
        Other => "other",
    }
}
fn permission_label(v: settings::PermissionMode) -> &'static str {
    use settings::PermissionMode::*;
    match v {
        Default => "default",
        AcceptEdits => "accept_edits",
        Plan => "plan",
        Blocked => "blocked",
    }
}
fn declared_sources(inventory: &settings::Inventory) -> Vec<DeclaredSource> {
    inventory
        .items()
        .iter()
        .map(|item| {
            let options = inventory
                .declared_options()
                .iter()
                .find(|o| o.source == item.source);
            DeclaredSource {
                source: source_label(item.source),
                presence: match item.presence {
                    settings::Presence::Missing => "missing",
                    settings::Presence::Present => "present",
                    settings::Presence::External => "external",
                },
                prohibited: item.prohibited,
                findings: item.findings.iter().copied().map(finding_label).collect(),
                servers: item.server_count,
                model: options.and_then(|o| o.model).map(model_label),
                effort: options.and_then(|o| o.effort).map(effort_label),
                max_effort: options.and_then(|o| o.max_effort).map(effort_label),
                permissions: options.and_then(|o| o.permissions).map(permission_label),
                declared_model_count: options.and_then(|o| o.declared_model_count),
                has_model_overrides: options.is_some_and(|o| o.has_model_overrides),
                has_fallback: options.is_some_and(|o| o.has_fallback),
                has_model_picker: options.is_some_and(|o| o.has_model_picker),
            }
        })
        .collect()
}
pub async fn inspect_declared<A: Authority, B: OsStore>(
    db: &Instance,
    uid: u32,
    session: &SessionId,
    broker: &mut host::Service<B>,
    selection: &mut Selection<A>,
    managed: Option<&std::path::Path>,
    mut clock: impl FnMut() -> u64,
) -> Result<DeclaredSettings, Error> {
    let binding = registered_binding(db, uid, session, selection).await?;
    let before = selection.revalidate(|| Ok(clock()))?;
    let wall_before = storage_now()?;
    binding.verify(db, broker, wall_before).await?;
    let inventory = selection.inspect_declared(managed, || Ok(clock()))?;
    selection.revalidate(|| Ok(clock()))?;
    binding.verify(db, broker, storage_after(wall_before, storage_now()?)?).await?;
    inventory.recheck().map_err(catalog::Error::Config)?;
    let now = selection.revalidate(|| Ok(clock()))?;
    if now < before || now - before > 2_000 {
        return Err(Error::Review);
    }
    Ok(DeclaredSettings {
        account: selection.account().account.as_str().into(),
        session: session.as_str().into(),
        observed_ms: now,
        effective_model: None,
        effective_effort: None,
        provenance: "declared_settings_only",
        sources: declared_sources(&inventory),
    })
}

/// Explicit reviewed revocation of a registered, idle native profile.
/// Holding Catalog excludes an active or unresolved native journal owner.
/// This is local authorization revocation, not provider-side logout.
pub struct RevokeReview {
    pub account: ProviderAccountKey,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub confirmed: bool,
}
fn current_review(review: &RevokeReview, now: u64) -> bool {
    review.confirmed
        && review.account.epoch == 1
        && review.observed_ms <= now
        && now < review.expires_ms
        && review.expires_ms - review.observed_ms <= 60_000
}
pub async fn revoke_idle<B: OsStore>(
    db: &Instance,
    uid: u32,
    catalog: &Catalog,
    broker: &mut host::Service<B>,
    review: &RevokeReview,
    clock: impl FnMut() -> u64,
) -> Result<(), Error> {
    revoke_idle_inner(db,uid,catalog,broker,review,clock,RevocationMode::Available).await
}
/// Offline maintenance never enables the broker. Recovery can only finish
/// the exact F01 tombstone already present, never revoke a new account.
pub(crate) async fn revoke_suspended<B:OsStore>(
    db:&Instance,uid:u32,catalog:&Catalog,broker:&mut host::Service<B>,
    review:&RevokeReview,clock:impl FnMut()->u64,reconcile:bool,
)->Result<(),Error>{
    let mode=if reconcile{RevocationMode::RecoverSuspended}else{RevocationMode::Suspended};
    revoke_idle_inner(db,uid,catalog,broker,review,clock,mode).await
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum RevocationMode { Available, Suspended, RecoverSuspended }
impl RevocationMode{
    fn available(self)->bool{self==Self::Available}
    fn recovery(self)->bool{self==Self::RecoverSuspended}
    fn allows_saved(self,revoked:Option<u64>)->bool{revoked.is_some()==self.recovery()}
}
#[allow(clippy::too_many_arguments)]
async fn revoke_idle_inner<B:OsStore>(
    db:&Instance,uid:u32,catalog:&Catalog,broker:&mut host::Service<B>,
    review:&RevokeReview,mut clock:impl FnMut()->u64,mode:RevocationMode,
)->Result<(),Error>{
    let owner = db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let account = AccountKey {
        owner,
        provider: ProviderId::parse("claude").map_err(|_| Error::Review)?,
        account: AccountId::parse(&review.account.id).map_err(|_| Error::Review)?,
    };
    let saved = db
        .provider_account(uid, &review.account)
        .await?
        .ok_or(Error::Review)?;
    let start = clock();
    if !current_review(review, start)
        || saved.provider != ProviderKind::Claude
        || saved.billing != BillingKind::Subscription
        || !mode.allows_saved(saved.revoked_ms)
        || saved.revoked_ms.is_some_and(|at|at>start)
        || saved.bound_ms > start
        || !catalog.accounts()?.contains(&account)
        || !db.is_latest_provider_epoch(uid, &review.account).await?
    {
        return Err(Error::Review);
    }
    let inventory=broker.account_inventory(start,&account,0).await?;
    if inventory.account!=account||inventory.available!=mode.available()||
        broker.dispatch_held()||(!mode.recovery()&&inventory.revoked){
        return Err(Error::Review);
    }
    let now = clock();
    if now < start || !current_review(review, now) || !catalog.accounts()?.contains(&account)
        || !db.is_latest_provider_epoch(uid, &review.account).await?
        || db.provider_account(uid, &review.account).await?.as_ref() != Some(&saved) {
        return Err(Error::Review);
    }
    // Persist the local fence first. If F18 or the stop delivery fails,
    // the account remains denied in F01 and requires reconciliation.
    let tombstone=if mode.recovery(){
        saved.revoked_ms.ok_or(Error::Review)?
    }else{
        db.revoke_provider_account(uid,&review.account,now)
            .await.map_err(|_|Error::ReconciliationRequired)?;
        now
    };
    let revoked = revoke_broker(broker, &account, now, mode.available()).await;
    let readback = db.provider_account(uid, &review.account).await
        .map_err(|_| Error::ReconciliationRequired)?;
    if readback.is_none_or(|s| s.key!=saved.key||s.provider!=saved.provider||
        s.billing!=saved.billing||s.bound_ms!=saved.bound_ms||s.revoked_ms!=Some(tombstone)) {
        return Err(Error::ReconciliationRequired);
    }
    revoked?;
    let at = clock();
    if at < now || !current_review(review, at) {
        return Err(Error::ReconciliationRequired);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn storage_clock_regression_is_not_a_native_lease() {
        assert_eq!(storage_after(1_700_000_000_000,1_700_000_000_001).ok(),Some(1_700_000_000_001));
        assert!(storage_after(1_700_000_000_000,12).is_err());
        assert!(storage_after(100,99).is_err());
    }
    #[test]
    fn registration_and_recovery_are_distinct_modes(){
        assert!(RegistrationMode::Available.available());
        assert!(!RegistrationMode::Suspended.available());
        assert!(!RegistrationMode::RecoverSuspended.available());
        assert!(RegistrationMode::Suspended.allows_existing(false));
        assert!(!RegistrationMode::Suspended.allows_existing(true));
        assert!(!RegistrationMode::Available.allows_existing(true));
        assert!(RegistrationMode::RecoverSuspended.allows_existing(true));
        assert!(!RegistrationMode::RecoverSuspended.allows_existing(false));
    }
    #[test]
    fn suspended_recovery_requires_existing_tombstone(){
        assert!(RevocationMode::Available.available());
        assert!(!RevocationMode::Suspended.available());
        assert!(!RevocationMode::RecoverSuspended.available());
        assert!(RevocationMode::Suspended.allows_saved(None));
        assert!(!RevocationMode::Suspended.allows_saved(Some(5)));
        assert!(RevocationMode::RecoverSuspended.allows_saved(Some(5)));
        assert!(!RevocationMode::RecoverSuspended.allows_saved(None));
    }
    #[test]
    fn revocation_confirmation_expires_and_cannot_reuse_account_epoch() {
        let mut review = RevokeReview {
            account: ProviderAccountKey {
                id: "claude-one".into(),
                epoch: 1,
            },
            observed_ms: 10,
            expires_ms: 20,
            evidence: EvidenceId::parse("confirm").unwrap(),
            confirmed: true,
        };
        assert!(current_review(&review, 10));
        assert!(current_review(&review, 19));
        assert!(!current_review(&review, 9));
        assert!(!current_review(&review, 20));
        review.account.epoch = 2;
        assert!(!current_review(&review, 15));
        review.account.epoch = 1;
        review.confirmed = false;
        assert!(!current_review(&review, 15));
    }
}
