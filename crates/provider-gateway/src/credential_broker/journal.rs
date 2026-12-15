//! Durable principal-wide revocations and conservative dispatch hold.
//! The caller owns an authenticated external revision anchor and exclusive
//! F01 host lease. Never restore grants, bearer material or live processes.
//! Candidate schema is not applied here; no direct remote endpoint.
use super::*;
use crate::{
    AccountId, ProviderId,
    credential_vault::{OsStore, Slot, journal::DurableVault},
};
use ai_domain::OwnerId;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_EPOCHS: usize = 4096;
const MAX_EVIDENCE: usize = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalError {
    Broker(Error),
    Storage,
    Invalid,
    Stale,
    Busy,
    Recovery,
    Poisoned,
    Vault,
    Anchor,
}

impl From<Error> for JournalError {
    fn from(error: Error) -> Self {
        Self::Broker(error)
    }
}

// V1 represented Git/native as booleans. V2 uses named service tags.
// An old reader rejects V2 instead of interpreting connector as Git.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ServiceName {
    Git,
    NativeProvider,
    Connector,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
enum ServiceWire {
    Legacy(bool),
    Named(ServiceName),
}
impl ServiceWire {
    fn from_service(s: Service) -> Self {
        Self::Named(match s {
            Service::Git => ServiceName::Git,
            Service::NativeProvider => ServiceName::NativeProvider,
            Service::Connector => ServiceName::Connector,
        })
    }
    fn service(self) -> Service {
        match self {
            Self::Legacy(false) | Self::Named(ServiceName::Git) => Service::Git,
            Self::Legacy(true) | Self::Named(ServiceName::NativeProvider) => {
                Service::NativeProvider
            }
            Self::Named(ServiceName::Connector) => Service::Connector,
        }
    }
    fn version_matches(self, version: u8) -> bool {
        matches!(
            (self, version),
            (Self::Legacy(_), 1) | (Self::Named(_), 2 | 3)
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    epoch: Hash,
    grant_id: u64,
    node: Hash,
    job: String,
    account: AccountIndex,
    locator: Hash,
    #[serde(rename = "native")]
    service: ServiceWire,
    vault_use: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    git_inventory: Option<super::recovery::LinuxGitInventory>,
}

impl Hold {
    fn from_dispatch(d: &Dispatch) -> Self {
        let g = d.grant();
        let a = d.access();
        Self {
            epoch: g.broker_epoch,
            grant_id: g.id,
            node: a.node.id,
            job: a.job.id.as_str().to_owned(),
            account: account_index(&a.credential.account),
            locator: a.credential.id,
            service: ServiceWire::from_service(a.credential.service),
            vault_use: false,
            git_inventory: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u8,
    clock_ms: u64,
    epochs: Vec<Hash>,
    nodes: Vec<Hash>,
    credentials: Vec<Hash>,
    jobs: Vec<String>,
    accounts: Vec<AccountIndex>,
    locators: Vec<(Hash, AccountIndex, ServiceWire, u64)>,
    evidence: Vec<String>,
    hold: Option<Hold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    available: Option<bool>,
}

fn valid_account(a: &AccountIndex) -> bool {
    OwnerId::parse(&a.0).is_ok()
        && ProviderId::parse(&a.1).is_ok()
        && AccountId::parse(&a.2).is_ok()
}

fn unique<T: Ord>(values: &[T], max: usize) -> bool {
    values.len() <= max && values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

impl Checkpoint {
    fn capture(b: &Broker, epochs: &[Hash], hold: Option<Hold>) -> Self {
        Self {
            version: 3,
            clock_ms: b.now,
            epochs: epochs.to_vec(),
            nodes: b.revoked_nodes.iter().copied().collect(),
            credentials: b.revoked_credentials.iter().copied().collect(),
            jobs: b.revoked_jobs.iter().cloned().collect(),
            accounts: b.revoked_accounts.iter().cloned().collect(),
            locators: b
                .locator_accounts
                .iter()
                .map(|(id, (account, service, generation))| {
                    (
                        *id,
                        account.clone(),
                        ServiceWire::from_service(*service),
                        *generation,
                    )
                })
                .collect(),
            evidence: b.evidence.iter().cloned().collect(),
            hold,
            available: Some(b.available),
        }
    }

    fn validate(&self) -> Result<(), JournalError> {
        if !matches!(self.version, 1 | 2 | 3)
            || (self.version == 3) != self.available.is_some()
            || self.epochs.is_empty()
            || !unique(&self.epochs, MAX_EPOCHS)
            || !self.epochs.iter().copied().all(valid)
            || !unique(&self.nodes, MAX_REVOCATIONS)
            || !self.nodes.iter().copied().all(valid)
            || !unique(&self.credentials, MAX_REVOCATIONS)
            || !self.credentials.iter().copied().all(valid)
            || !unique(&self.jobs, MAX_REVOCATIONS)
            || self.jobs.iter().any(|id| JobId::parse(id).is_err())
            || !unique(&self.accounts, MAX_REVOCATIONS)
            || !self.accounts.iter().all(valid_account)
            || !unique(&self.evidence, MAX_EVIDENCE)
            || self
                .evidence
                .iter()
                .any(|id| EvidenceId::parse(id).is_err())
            || self.locators.len() > MAX_GRANTS
            || self
                .locators
                .iter()
                .map(|r| r.0)
                .collect::<BTreeSet<_>>()
                .len()
                != self.locators.len()
            || self
                .locators
                .iter()
                .any(|(id, account, service, generation)| {
                    !valid(*id)
                        || !valid_account(account)
                        || *generation == 0
                        || !service.version_matches(self.version)
                })
        {
            return Err(JournalError::Invalid);
        }
        if let Some(h) = &self.hold {
            if !self.epochs.contains(&h.epoch)
                || h.grant_id == 0
                || !valid(h.node)
                || JobId::parse(&h.job).is_err()
                || !valid_account(&h.account)
                || !h.service.version_matches(self.version)
                || h.git_inventory.as_ref().is_some_and(|inventory|
                    h.service.service()!=Service::Git || !inventory.valid())
                || !self.locators.iter().any(|(id, a, service, _)| {
                    *id == h.locator && *a == h.account && service.service() == h.service.service()
                })
            {
                return Err(JournalError::Invalid);
            }
        }
        Ok(())
    }

    fn encode(&self) -> Result<String, JournalError> {
        self.validate()?;
        let data = serde_json::to_string(self).map_err(|_| JournalError::Invalid)?;
        if data.len() > MAX_BYTES {
            return Err(JournalError::Invalid);
        }
        Ok(data)
    }

    fn decode(data: &str) -> Result<Self, JournalError> {
        if data.len() > MAX_BYTES {
            return Err(JournalError::Invalid);
        }
        let checkpoint: Self = serde_json::from_str(data).map_err(|_| JournalError::Invalid)?;
        checkpoint.validate()?;
        Ok(checkpoint)
    }
}

/// Singleton per principal installation, not per provider account. This
/// prevents selecting another account to bypass a recovered native hold.
/// Owner ID is the authenticated installation owner, not a worker claim.
pub struct SqliteAuthorityJournal {
    pool: SqlitePool,
    owner: OwnerId,
    anchor: Option<super::anchor::Binding>,
}

impl SqliteAuthorityJournal {
    /// Unanchored laboratory constructor. Production must use anchored().
    pub fn new(pool: SqlitePool, owner: OwnerId) -> Self {
        Self {
            pool,
            owner,
            anchor: None,
        }
    }
    pub fn anchored(
        pool: SqlitePool,
        owner: OwnerId,
        anchor: super::anchor::Binding,
    ) -> Result<Self, JournalError> {
        if !anchor.matches(&owner, super::anchor::Kind::Authority) {
            return Err(JournalError::Anchor);
        }
        Ok(Self {
            pool,
            owner,
            anchor: Some(anchor),
        })
    }

    async fn load_raw(&self) -> Result<(u64, String), JournalError> {
        let row: Option<(i64, String)> = sqlx::query_as(
            "SELECT revision,snapshot FROM credential_authority WHERE singleton=1 AND owner_id=? AND length(CAST(snapshot AS BLOB))<=?")
            .bind(self.owner.as_str()).bind(MAX_BYTES as i64).fetch_optional(&self.pool).await.map_err(|_| JournalError::Storage)?;
        let (revision, data) = row.ok_or(JournalError::Invalid)?;
        Ok((
            u64::try_from(revision).map_err(|_| JournalError::Invalid)?,
            data,
        ))
    }

    async fn load(&self) -> Result<(u64, Checkpoint), JournalError> {
        let (revision, data) = self.load_raw().await?;
        if let Some(anchor) = &self.anchor {
            anchor
                .verify(revision, &data)
                .map_err(|_| JournalError::Anchor)?;
        }
        Ok((revision, Checkpoint::decode(&data)?))
    }

    /// Read-only validation before opening the OS backend or changing the
    /// persisted authority. Open repeats validation under the same lease.
    pub(crate) async fn preflight(
        &self,
        expected_revision: u64,
        epoch: Hash,
        now: u64,
    ) -> Result<(), JournalError> {
        if self.anchor.is_none() {
            return Err(JournalError::Anchor);
        }
        let (revision, checkpoint) = self.load().await?;
        if expected_revision != revision
            || now < checkpoint.clock_ms
            || checkpoint.epochs.contains(&epoch)
        {
            return Err(JournalError::Stale);
        }
        if !valid(epoch) || checkpoint.epochs.len() >= MAX_EPOCHS {
            return Err(JournalError::Invalid);
        }
        Ok(())
    }

    async fn insert(&self, c: &Checkpoint) -> Result<(), JournalError> {
        let data = c.encode()?;
        if let Some(anchor) = &self.anchor {
            let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_authority")
                .fetch_one(&self.pool)
                .await
                .map_err(|_| JournalError::Storage)?;
            if exists != 0 {
                return Err(JournalError::Stale);
            }
            anchor.provision(&data).map_err(|_| JournalError::Anchor)?;
        }
        let result = sqlx::query("INSERT INTO credential_authority(singleton,owner_id,revision,snapshot) VALUES (1,?,0,?) ON CONFLICT(singleton) DO NOTHING")
            .bind(self.owner.as_str()).bind(data).execute(&self.pool).await.map_err(|_| JournalError::Storage)?;
        if result.rows_affected() != 1 {
            return Err(JournalError::Stale);
        }
        Ok(())
    }

    async fn save(&self, revision: u64, c: &Checkpoint) -> Result<u64, JournalError> {
        let old = i64::try_from(revision).map_err(|_| JournalError::Invalid)?;
        let next = old.checked_add(1).ok_or(JournalError::Invalid)?;
        let data = c.encode()?;
        if let Some(anchor) = &self.anchor {
            let (current, raw) = self.load_raw().await?;
            if current != revision {
                return Err(JournalError::Stale);
            }
            anchor
                .advance(revision, &raw, &data)
                .map_err(|_| JournalError::Anchor)?;
        }
        let result = sqlx::query("UPDATE credential_authority SET revision=?,snapshot=? WHERE singleton=1 AND owner_id=? AND revision=?")
            .bind(next).bind(data).bind(self.owner.as_str()).bind(old).execute(&self.pool).await.map_err(|_| JournalError::Storage)?;
        if result.rows_affected() != 1 {
            return Err(JournalError::Stale);
        }
        Ok(next as u64)
    }
}

/// The terminal was verified, but the authority/vault closure has not
/// yet committed. Keep the same stop source alive until that boundary.
struct AcceptedFlight {
    grant: Grant,
    deadline_ms: u64,
    stop: super::supervised::StopSource,
}

/// Single writer, with a principal-wide single-dispatch limit. The limit
/// is intentionally conservative pending durable per-account effect leases.
/// No mutable reference to the underlying volatile Broker is exported.
pub struct DurableBroker {
    broker: Broker,
    journal: SqliteAuthorityJournal,
    revision: u64,
    epochs: Vec<Hash>,
    hold: Option<Hold>,
    live: Option<Grant>,
    poisoned: bool,
    connector_outcome: Option<Outcome>,
    push_outcome: Option<Outcome>,
    native_terminal: Option<super::native_adapter::Terminal>,
    flight: Option<super::supervised::Flight>,
    accepted: Option<AcceptedFlight>,
}

impl DurableBroker {
    pub async fn initialize(
        journal: SqliteAuthorityJournal,
        epoch: Hash,
        now: u64,
    ) -> Result<Self, JournalError> {
        Self::initialize_with_availability(journal, epoch, now, true).await
    }

    /// The product startup path never persists an initially enabled broker.
    pub(crate) async fn initialize_suspended(
        journal: SqliteAuthorityJournal,
        epoch: Hash,
        now: u64,
    ) -> Result<Self, JournalError> {
        Self::initialize_with_availability(journal, epoch, now, false).await
    }

    async fn initialize_with_availability(
        journal: SqliteAuthorityJournal,
        epoch: Hash,
        now: u64,
        available: bool,
    ) -> Result<Self, JournalError> {
        let mut broker = Broker::new(epoch, now)?;
        broker.available = available;
        let epochs = vec![epoch];
        journal
            .insert(&Checkpoint::capture(&broker, &epochs, None))
            .await?;
        Ok(Self {
            broker,
            journal,
            revision: 0,
            epochs,
            hold: None,
            live: None,
            poisoned: false,
            connector_outcome: None,
            push_outcome: None,
            native_terminal: None,
            flight: None,
            accepted: None,
        })
    }

    /// Requires a trusted expected revision and a fresh random epoch.
    /// No grant, nonce, process or review is reconstructed across restarts.
    pub async fn open(
        journal: SqliteAuthorityJournal,
        expected_revision: u64,
        epoch: Hash,
        now: u64,
    ) -> Result<Self, JournalError> {
        Self::open_with_availability(journal, expected_revision, epoch, now, false).await
    }

    /// Persist the fresh epoch and disabled authority in the SAME CAS.
    /// No intermediate enabled checkpoint, even if startup is interrupted.
    pub(crate) async fn open_suspended(
        journal: SqliteAuthorityJournal,
        expected_revision: u64,
        epoch: Hash,
        now: u64,
    ) -> Result<Self, JournalError> {
        Self::open_with_availability(journal, expected_revision, epoch, now, true).await
    }

    async fn open_with_availability(
        journal: SqliteAuthorityJournal,
        expected_revision: u64,
        epoch: Hash,
        now: u64,
        suspend: bool,
    ) -> Result<Self, JournalError> {
        let (revision, c) = journal.load().await?;
        if expected_revision != revision || now < c.clock_ms || c.epochs.contains(&epoch) {
            return Err(JournalError::Stale);
        }
        if c.epochs.len() >= MAX_EPOCHS {
            return Err(JournalError::Invalid);
        }
        let mut broker = Broker::new(epoch, now)?;
        broker.available = !suspend && c.available.unwrap_or(true);
        broker.revoked_nodes = c.nodes.into_iter().collect();
        broker.revoked_credentials = c.credentials.into_iter().collect();
        broker.revoked_jobs = c.jobs.into_iter().collect();
        broker.revoked_accounts = c.accounts.into_iter().collect();
        broker.locator_accounts = c
            .locators
            .into_iter()
            .map(|(id, a, service, g)| (id, (a, service.service(), g)))
            .collect();
        broker.evidence = c.evidence.into_iter().collect();
        let mut epochs = c.epochs;
        epochs.push(epoch);
        let mut this = Self {
            broker,
            journal,
            revision,
            epochs,
            hold: c.hold.map(|mut h| {
                h.service = ServiceWire::from_service(h.service.service());
                h
            }),
            live: None,
            poisoned: false,
            connector_outcome: None,
            push_outcome: None,
            native_terminal: None,
            flight: None,
            accepted: None,
        };
        this.persist().await?;
        Ok(this)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn anchored(&self) -> bool {
        self.journal.anchor.is_some()
    }
    pub(crate) fn owner(&self) -> &OwnerId {
        &self.journal.owner
    }
    pub(crate) fn check_new_slot(&self, slot: &Slot) -> Result<(), JournalError> {
        if slot.account.owner != self.journal.owner
            || self
                .broker
                .revoked_accounts
                .contains(&account_index(&slot.account))
            || self.broker.revoked_credentials.contains(&slot.locator)
            || self.broker.locator_accounts.contains_key(&slot.locator)
            || slot.purpose == crate::credential_vault::Purpose::NativeProvider
        {
            return Err(JournalError::Invalid);
        }
        Ok(())
    }
    pub(crate) fn installation(&self) -> Option<Hash> {
        self.journal
            .anchor
            .as_ref()
            .map(super::anchor::Binding::installation)
    }
    pub(crate) async fn verify_current(&self) -> Result<(), JournalError> {
        self.healthy()?;
        let (revision, _) = self.journal.load().await?;
        if revision != self.revision {
            return Err(JournalError::Stale);
        }
        Ok(())
    }
    /// Stop locally even when storage cannot be trusted. Do not write to
    /// a stale journal. The instance is permanently poisoned until reopen.
    pub(crate) fn emergency_stop(&mut self) -> Vec<Grant> {
        self.poisoned = true;
        let _ = self.broker.set_available(self.broker.now, false, false);
        self.signal_stops();
        self.broker.stop_required()
    }
    pub(crate) fn signal_stops(&self) {
        if let Some(flight) = &self.flight {
            if self.poisoned
                || !self.broker.available
                || self.broker.phase(&flight.grant) != Some(Phase::Dispatched)
            {
                flight.stop.request();
            }
        }
        if let Some(accepted) = &self.accepted {
            if self.poisoned || !self.broker.available
                || !matches!(self.broker.phase(&accepted.grant),
                    Some(Phase::Dispatched | Phase::Completed | Phase::Failed | Phase::Cancelled))
                || accepted.stop.expired()
            {
                accepted.stop.request();
            }
        }
    }
    fn stop_source(&self) -> Option<&super::supervised::StopSource> {
        self.flight.as_ref().map(|f| &f.stop)
            .or_else(|| self.accepted.as_ref().map(|f| &f.stop))
    }

    pub(crate) fn check_pair<B: OsStore>(
        &self,
        vault: &DurableVault<B>,
    ) -> Result<(), JournalError> {
        if !vault.owner_matches(&self.journal.owner) || self.installation() != vault.installation()
        {
            return Err(JournalError::Anchor);
        }
        Ok(())
    }
    pub(crate) async fn close_dispatch<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        grant: &Grant,
    ) -> Result<(), JournalError> {
        self.check_pair(vault)?;
        if self.hold.as_ref().is_some_and(|h| h.vault_use) {
            self.release_vault(vault, grant).await
        } else {
            self.release(grant).await
        }
    }
    pub fn available(&self) -> bool {
        !self.poisoned && self.broker.available
    }
    /// A disabled principal stays disabled across restarts. Re-enabling
    /// requires explicit confirmation and no unresolved effect.
    pub async fn set_available(
        &mut self,
        now: u64,
        available: bool,
        confirmed: bool,
    ) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        if available {
            self.ready()?;
        }
        let stops = self.broker.set_available(now, available, confirmed)?;
        self.persist().await?;
        Ok(stops)
    }
    pub fn recovery_required(&self) -> bool {
        self.hold.is_some() && self.live.is_none()
    }
    pub(crate) fn recovered_effect(&self) -> Option<super::recovery::Effect> {
        if !self.recovery_required() {
            return None;
        }
        self.held_effect()
    }

    /// The interrupted local launch may not have returned a handle or
    /// registered a stop signal. Still correlate the anchored hold to
    /// the exact live grant, never manufacture a supervisor identity.
    #[cfg(target_os = "linux")]
    pub(super) fn unregistered_git_effect(&self,grant:&Grant)
        -> Result<super::recovery::Effect,JournalError>{
        self.same_live(grant)?;
        if self.broker.phase(grant)!=Some(Phase::Unknown) || self.accepted.is_some(){
            return Err(JournalError::Recovery);
        }
        let effect=self.held_effect().ok_or(JournalError::Recovery)?;
        if effect.git_inventory.is_none() || effect.service!=Service::Git
            || effect.epoch!=grant.broker_epoch || effect.grant_id!=grant.id
        {return Err(JournalError::Recovery);}
        Ok(effect)
    }

    #[cfg(target_os="linux")]
    pub(super) fn live_custodied_git_effect(&self,grant:&Grant)
        ->Result<Option<super::recovery::Effect>,JournalError>{
        self.same_live(grant)?;
        if !self.hold.as_ref().is_some_and(|h|h.git_inventory.is_some()){
            return Ok(None);
        }
        let effect=self.held_effect().ok_or(JournalError::Recovery)?;
        if effect.service!=Service::Git || effect.epoch!=grant.broker_epoch
            || effect.grant_id!=grant.id {return Err(JournalError::Recovery);}
        Ok(Some(effect))
    }

    fn held_effect(&self)->Option<super::recovery::Effect>{
        let h = self.hold.as_ref()?;
        let (account, service, generation) = self.broker.locator_accounts.get(&h.locator)?;
        if account != &h.account || *service != h.service.service() {
            return None;
        }
        Some(super::recovery::Effect {
            epoch: h.epoch,
            grant_id: h.grant_id,
            node: h.node,
            job: JobId::parse(&h.job).ok()?,
            locator: h.locator,
            generation: *generation,
            account: AccountKey {
                owner: OwnerId::parse(&account.0).ok()?,
                provider: ProviderId::parse(&account.1).ok()?,
                account: AccountId::parse(&account.2).ok()?,
            },
            service: *service,
            vault_use: h.vault_use,
            git_inventory: h.git_inventory.clone(),
        })
    }
    pub(crate) fn recovery_evidence_available(&self, evidence: &EvidenceId) -> bool {
        !self.broker.evidence.contains(evidence.as_str())
            && self.broker.evidence.len() < MAX_EVIDENCE
    }
    pub(crate) fn account_revoked(&self, account: &AccountKey) -> bool {
        self.broker
            .revoked_accounts
            .contains(&account_index(account))
    }
    pub(crate) fn locator_revoked(&self, locator: Hash) -> bool {
        self.broker.revoked_credentials.contains(&locator)
    }
    pub fn dispatch_held(&self) -> bool {
        self.hold.is_some()
    }
    pub fn phase(&self, g: &Grant) -> Option<Phase> {
        self.broker.phase(g)
    }
    pub fn stop_required(&self) -> Vec<Grant> {
        self.broker.stop_required()
    }

    fn healthy(&self) -> Result<(), JournalError> {
        if self.poisoned {
            Err(JournalError::Poisoned)
        } else {
            Ok(())
        }
    }
    fn ready(&self) -> Result<(), JournalError> {
        self.healthy()?;
        if self.hold.is_some() {
            return Err(JournalError::Busy);
        }
        Ok(())
    }
    fn same_live(&self, g: &Grant) -> Result<(), JournalError> {
        self.healthy()?;
        if self.hold.is_none() || self.live.as_ref() != Some(g) {
            return Err(JournalError::Recovery);
        }
        Ok(())
    }
    async fn persist(&mut self) -> Result<(), JournalError> {
        self.signal_stops();
        self.poisoned = true;
        let mut stop_on_failure =
            super::supervised::StopOnFailure(
                self.flight.as_ref().map(|f| &f.stop)
                    .or_else(|| self.accepted.as_ref().map(|f| &f.stop)),
            );
        self.revision = self
            .journal
            .save(
                self.revision,
                &Checkpoint::capture(&self.broker, &self.epochs, self.hold.clone()),
            )
            .await?;
        stop_on_failure.0 = None;
        self.poisoned = false;
        Ok(())
    }

    pub fn review(
        &mut self,
        now: u64,
        access: Access,
        live: &Live,
        evidence: EvidenceId,
        ttl: u64,
    ) -> Result<Review, JournalError> {
        self.ready()?;
        Ok(self.broker.review(now, access, live, evidence, ttl)?)
    }

    pub async fn issue(
        &mut self,
        now: u64,
        review: Review,
        live: &Live,
        nonce: Hash,
        confirmed: bool,
        push_confirmed: bool,
    ) -> Result<Grant, JournalError> {
        self.ready()?;
        if self.broker.evidence.len() >= MAX_EVIDENCE - 2
            || (self.broker.locator_accounts.len() >= MAX_GRANTS
                && !self
                    .broker
                    .locator_accounts
                    .contains_key(&review.access().credential.id))
        {
            return Err(JournalError::Invalid);
        }
        let grant = self
            .broker
            .issue(now, review, live, nonce, confirmed, push_confirmed)?;
        // Persist locator generation and consumed review evidence before
        // returning a grant. A failed CAS cannot deliver that grant.
        self.persist().await?;
        Ok(grant)
    }

    pub async fn redeem(
        &mut self,
        now: u64,
        grant: Grant,
        authenticated: Node,
        live: &Live,
    ) -> Result<Dispatch, JournalError> {
        self.redeem_with_inventory(now, grant, authenticated, live, None).await
    }

    /// The physical inventory is anchored in the same CAS as redemption,
    /// not first written when a token is borrowed. vault_use remains false
    /// until the separate Use dependency is persisted.
    pub(super) async fn redeem_with_inventory(
        &mut self,now:u64,grant:Grant,authenticated:Node,live:&Live,
        inventory:Option<super::recovery::LinuxGitInventory>,
    )->Result<Dispatch,JournalError>{
        self.ready()?;
        if let Some(record)=&inventory {
            let Operation::Git(op)=&live.access.operation else {
                return Err(JournalError::Recovery);
            };
            if !matches!(op.action,GitAction::Clone|GitAction::Fetch)
                || !record.valid() || record.repository!=op.repository
            {return Err(JournalError::Recovery);}
        }
        let dispatch = self.broker.redeem(now, grant, authenticated, live)?;
        let mut hold=Hold::from_dispatch(&dispatch);
        hold.git_inventory=inventory;
        self.hold = Some(hold);
        self.live = Some(grant);
        self.connector_outcome = None;
        self.push_outcome = None;
        self.native_terminal = None;
        self.flight = None;
        self.accepted = None;
        self.persist().await?;
        Ok(dispatch)
    }

    pub fn revalidate(&mut self, now: u64, d: &Dispatch, live: &Live) -> Result<(), JournalError> {
        self.same_live(&d.grant())?;
        let result = self.broker.revalidate(now, d, live);
        self.signal_stops();
        Ok(result?)
    }

    /// Bridge to the durable vault. Record the dependency before touching
    /// that journal so a cancellation cannot take the non-vault release path.
    pub async fn use_vault_secret<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        consume: impl FnOnce(&[u8]) -> Result<(), ()>,
    ) -> Result<(), JournalError> {
        if matches!(
            &d.access().operation,
            Operation::Connector(_) | Operation::Native(_)
        ) || self.hold.as_ref().is_some_and(|h|h.git_inventory.is_some()) {
            return Err(JournalError::Broker(Error::Denied));
        }
        self.use_vault_secret_inner(vault, now, d, live, consume)
            .await
    }

    async fn use_vault_secret_inner<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        consume: impl FnOnce(&[u8]) -> Result<(), ()>,
    ) -> Result<(), JournalError> {
        self.check_pair(vault)?;
        self.same_live(&d.grant())?;
        if self
            .broker
            .entries
            .get(&d.grant().id)
            .is_some_and(|e| e.local_secret_claimed)
        {
            return Err(JournalError::Busy);
        }
        let hold = self.hold.as_mut().ok_or(JournalError::Recovery)?;
        if hold.vault_use {
            return Err(JournalError::Busy);
        }
        hold.vault_use = true;
        self.persist().await?;
        vault
            .use_secret(now, &mut self.broker, d, live, consume)
            .await
            .map_err(|_| JournalError::Vault)
    }

    /// Bounded local-only diagnostic projection. Default policy suppresses
    /// all output. This does not certify remote redaction or set
    /// ResultMetadata::redaction_verified; that remains a separate host gate.
    pub async fn use_vault_diagnostic<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        policy: crate::credential_vault::redaction::Policy,
        consume: impl FnOnce(&[u8], &mut crate::credential_vault::redaction::Capture) -> Result<(), ()>,
    ) -> Result<crate::credential_vault::redaction::Result, JournalError> {
        use crate::credential_vault::redaction::Capture;
        let mut projected = None;
        let mut capture = Capture::new(policy, d.access().limits.max_result_bytes);
        self.use_vault_secret(vault, now, d, live, |secret| {
            consume(secret, &mut capture)?;
            projected = Some(capture.finish(secret));
            Ok(())
        })
        .await?;
        projected.ok_or(JournalError::Vault)
    }

    /// Typed connector path is the only durable broker entry point for
    /// connector custody. No generic callback exposed to workers.
    pub async fn execute_connector<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &super::connector_adapter::Request,
        host: &super::connector_adapter::HostObservation,
        adapter: &mut impl super::connector_adapter::LocalConnectorAdapter,
    ) -> Result<Outcome, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = match super::connector_adapter::prepare(now, d, request, host) {
            Ok(p) => p,
            Err(_) => {
                self.broker.interrupt(now, &d.grant())?;
                return Err(JournalError::Broker(Error::Denied));
            }
        };
        let mut outcome = None;
        self.use_vault_secret_inner(vault, now, d, live, |secret| {
            let result = adapter.execute(&prepared, secret);
            outcome = Some(result);
            if result == Outcome::Ambiguous {
                Err(())
            } else {
                Ok(())
            }
        })
        .await?;
        let result = outcome.ok_or(JournalError::Vault)?;
        self.connector_outcome = Some(result);
        Ok(result)
    }

    /// Invoke an already authenticated official local native session, never
    /// read subscription tokens from the OS vault. Durable dispatch precedes
    /// the one-shot adapter call; crash or invalid evidence retains the hold.
    pub fn execute_native(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        reviewed_request: &[u8],
        host: &super::native_adapter::HostObservation,
        adapter: &mut impl super::native_adapter::LocalNativeAdapter,
    ) -> Result<super::native_adapter::Terminal, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = match super::native_adapter::prepare(
            now,
            d,
            live,
            reviewed_request,
            host,
            adapter.surface(),
        ) {
            Ok(p) => p,
            Err(error) => {
                self.broker.interrupt(now, &d.grant())?;
                return Err(JournalError::Broker(
                    if error == super::native_adapter::Error::Budget {
                        Error::Budget
                    } else {
                        Error::Denied
                    },
                ));
            }
        };
        if self.hold.as_ref().is_some_and(|h| h.vault_use || h.git_inventory.is_some())
            || !self.broker.claim_local_secret(now, d)?
        {
            return Err(JournalError::Busy);
        }
        let terminal = match adapter
            .execute(&prepared, reviewed_request)
            .verified(&prepared)
        {
            Ok(value) => value,
            Err(error) => {
                self.broker.interrupt(now, &d.grant())?;
                return Err(JournalError::Broker(
                    if error == super::native_adapter::Error::Budget {
                        Error::Budget
                    } else {
                        Error::Evidence
                    },
                ));
            }
        };
        self.native_terminal = Some(terminal);
        Ok(terminal)
    }

    // Tighten (never extend) the execution deadline using local host proof
    // and slot expiry. Maintenance can observe it while the effect runs.
    fn limit_flight(&mut self, now: u64, d: &Dispatch, deadline: u64) -> Result<u64, JournalError> {
        if self.flight.is_some() || self.accepted.is_some() {
            return Err(JournalError::Busy);
        }
        let entry = self
            .broker
            .entries
            .get_mut(&d.grant().id)
            .ok_or(JournalError::Broker(Error::Stale))?;
        let deadline = deadline
            .min(d.deadline_ms())
            .min(entry.live_deadline)
            .min(entry.effect_deadline.unwrap_or(d.deadline_ms()));
        if now >= deadline {
            return Err(JournalError::Busy);
        }
        entry.effect_deadline = Some(entry.effect_deadline.unwrap_or(deadline).min(deadline));
        entry.live_deadline = entry.live_deadline.min(deadline);
        Ok(deadline)
    }

    fn register_flight(
        &mut self,
        now: u64,
        d: &Dispatch,
        deadline: u64,
        expected: super::supervised::Expected,
        launched: Result<Hash, super::supervised::LaunchError>,
        stop: super::supervised::StopSource,
    ) -> Result<super::supervised::Ticket, JournalError> {
        let handle = match launched {
            Ok(handle) if valid(handle) && !stop.expired() && !stop.requested() => handle,
            _ => {
                self.broker.interrupt(now, &d.grant())?;
                return Err(JournalError::Recovery);
            }
        };
        let flight = super::supervised::Flight {
            grant: d.grant(),
            handle,
            deadline_ms: deadline,
            expected,
            stop,
        };
        let ticket = flight.ticket();
        self.flight = Some(flight);
        Ok(ticket)
    }

    pub(crate) fn launch_git(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repository: &super::git_adapter::Repository,
        request: &super::git_adapter::Request,
        host: &super::git_adapter::HostObservation,
        slot_deadline: u64,
        supervisor: &mut impl super::supervised::GitSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = super::git_adapter::prepare(now, d, repository, request, host)
            .map_err(|_| JournalError::Broker(Error::Denied))?;
        let deadline = self.limit_flight(now, d, slot_deadline.min(host.valid_until_ms))?;
        if self.hold.as_ref().is_some_and(|h| h.vault_use || h.git_inventory.is_some())
            || !self.broker.claim_local_secret(now, d)?
        {
            return Err(JournalError::Busy);
        }
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let launched = supervisor.launch(&d.grant(), &prepared, control);
        self.register_flight(
            now,
            d,
            deadline,
            super::supervised::Expected::Git,
            launched,
            stop,
        )
    }

    pub(crate) fn launch_push(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repository: &super::git_adapter::Repository,
        plan: &super::git_adapter::PushPlan,
        host: &super::git_adapter::PushObservation,
        slot_deadline: u64,
        supervisor: &mut impl super::supervised::PushSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = super::git_adapter::prepare_push(now, d, repository, plan, host)
            .map_err(|_| JournalError::Broker(Error::Denied))?;
        let deadline = self.limit_flight(now, d, slot_deadline.min(prepared.deadline_ms()))?;
        if self.hold.as_ref().is_some_and(|h| h.vault_use || h.git_inventory.is_some())
            || !self.broker.claim_local_secret(now, d)?
        {
            return Err(JournalError::Busy);
        }
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let launched = supervisor.launch(&d.grant(), &prepared, control);
        self.register_flight(
            now,
            d,
            deadline,
            super::supervised::Expected::Push(prepared),
            launched,
            stop,
        )
    }

    /// Vault-backed Git CLI only. Persist BOTH journals before borrowing
    /// any secret, then claim it exactly once using the same Dispatch.
    /// No fallback to the ordinary local-session Git supervisor.
    pub(crate) async fn launch_vault_git<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repository: &super::git_adapter::Repository,
        request: &super::git_adapter::Request,
        host: &super::git_adapter::HostObservation,
        slot_deadline: u64,
        supervisor: &mut impl super::supervised::VaultGitSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = super::git_adapter::prepare(now, d, repository, request, host)
            .map_err(|_| JournalError::Broker(Error::Denied))?;
        let super::git_adapter::Invocation::Git { staging, .. } = prepared.invocation() else {
            return Err(JournalError::Broker(Error::Denied));
        };
        let hold=self.hold.as_ref().ok_or(JournalError::Recovery)?;
        if hold.vault_use {return Err(JournalError::Busy);}
        let expected_inventory=hold.git_inventory.clone();
        let deadline = self.limit_flight(now, d, slot_deadline.min(prepared.deadline_ms()))?;
        let inventory = supervisor.recovery_inventory(&d.grant(), &prepared)
            .map_err(|_| JournalError::Recovery)?;
        // Never attach/replace the physical inventory after redemption.
        // Legacy in-memory fixtures may still have None on both sides.
        if inventory!=expected_inventory{return Err(JournalError::Recovery);}
        if let Some(record) = &inventory {
            let Operation::Git(op) = &d.access().operation else {
                return Err(JournalError::Recovery);
            };
            if !record.valid() || record.staging != *staging || record.repository != op.repository {
                return Err(JournalError::Recovery);
            }
        }
        // The inventory is already anchored by redemption. The inner
        // helper persists the additional vault_use dependency before the
        // OS store can expose any token.
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let mut launched = None;
        self.use_vault_secret_inner(vault, now, d, live, |secret| {
            if control.stop_requested() { return Err(()); }
            let result = supervisor.launch_with_secret(&d.grant(), &prepared, secret, control);
            let ok = result.as_ref().is_ok_and(|handle| valid(*handle));
            launched = Some(result);
            if ok { Ok(()) } else { Err(()) }
        }).await?;
        // The vault may revalidate the live observation during its Use
        // intent; never extend the original tighter monotonic deadline.
        self.limit_flight(now, d, deadline)?;
        self.register_flight(now, d, deadline, super::supervised::Expected::Git,
            launched.ok_or(JournalError::Recovery)?, stop)
    }

    /// The vault-backed push route uses the same durable credential Use
    /// protocol, and still accepts only the separately checked PushTerminal.
    pub(crate) async fn launch_vault_push<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repository: &super::git_adapter::Repository,
        plan: &super::git_adapter::PushPlan,
        host: &super::git_adapter::PushObservation,
        slot_deadline: u64,
        supervisor: &mut impl super::supervised::VaultPushSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = super::git_adapter::prepare_push(now, d, repository, plan, host)
            .map_err(|_| JournalError::Broker(Error::Denied))?;
        let deadline = self.limit_flight(now, d, slot_deadline.min(prepared.deadline_ms()))?;
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let mut launched = None;
        self.use_vault_secret_inner(vault, now, d, live, |secret| {
            if control.stop_requested() { return Err(()); }
            let result = supervisor.launch_with_secret(&d.grant(), &prepared, secret, control);
            let ok = result.as_ref().is_ok_and(|handle| valid(*handle));
            launched = Some(result);
            if ok { Ok(()) } else { Err(()) }
        }).await?;
        self.limit_flight(now, d, deadline)?;
        self.register_flight(now, d, deadline, super::supervised::Expected::Push(prepared),
            launched.ok_or(JournalError::Recovery)?, stop)
    }

    pub(crate) async fn launch_connector<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &super::connector_adapter::Request,
        host: &super::connector_adapter::HostObservation,
        slot_deadline: u64,
        supervisor: &mut impl super::supervised::ConnectorSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = super::connector_adapter::prepare(now, d, request, host)
            .map_err(|_| JournalError::Broker(Error::Denied))?;
        let deadline = self.limit_flight(now, d, slot_deadline.min(host.valid_until_ms))?;
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let mut launched = None;
        self.use_vault_secret_inner(vault, now, d, live, |secret| {
            let result = supervisor.launch(&d.grant(), &prepared, secret, control);
            let ok = result.as_ref().is_ok_and(|handle| valid(*handle));
            launched = Some(result);
            if ok { Ok(()) } else { Err(()) }
        })
        .await?;
        // The vault helper revalidates Live. Restore the tightened limit.
        self.limit_flight(now, d, deadline)?;
        self.register_flight(
            now,
            d,
            deadline,
            super::supervised::Expected::Connector,
            launched.ok_or(JournalError::Recovery)?,
            stop,
        )
    }

    pub(crate) fn launch_native(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        request: &[u8],
        host: &super::native_adapter::HostObservation,
        supervisor: &mut impl super::supervised::NativeSupervisor,
    ) -> Result<super::supervised::Ticket, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared =
            super::native_adapter::prepare(now, d, live, request, host, supervisor.surface())
                .map_err(|_| JournalError::Broker(Error::Denied))?;
        let deadline = self.limit_flight(now, d, prepared.deadline_ms())?;
        if self.hold.as_ref().is_some_and(|h| h.vault_use || h.git_inventory.is_some())
            || !self.broker.claim_local_secret(now, d)?
        {
            return Err(JournalError::Busy);
        }
        let (stop, control) = super::supervised::StopSource::pair(now, deadline);
        let launched = supervisor.launch(&d.grant(), &prepared, request, control);
        self.register_flight(
            now,
            d,
            deadline,
            super::supervised::Expected::Native(prepared),
            launched,
            stop,
        )
    }

    /// The supervisor reports a typed terminal event. Correlation failure,
    /// revocation, expired deadline, missing cleanup, or unknown usage never
    /// releases the hold and never creates a completion receipt.
    pub(crate) fn accept_terminal(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        ticket: super::supervised::Ticket,
        event: super::supervised::Observation,
    ) -> Result<Outcome, JournalError> {
        use super::supervised::{Expected, Terminal};
        self.same_live(&d.grant())?;
        let validation = self.broker.revalidate(now, d, live);
        self.signal_stops();
        validation?;
        let flight = self.flight.as_ref().ok_or(JournalError::Recovery)?;
        if flight.grant != d.grant()
            || !flight.matches(&ticket, &event)
            || now >= flight.deadline_ms
            || flight.stop.expired()
            || flight.stop.requested()
        {
            self.broker.interrupt(now, &d.grant())?;
            self.signal_stops();
            return Err(JournalError::Broker(Error::Evidence));
        }
        let flight = self.flight.take().ok_or(JournalError::Recovery)?;
        let outcome = match (flight.expected, event.terminal) {
            (
                Expected::Git,
                Terminal::Git {
                    outcome,
                    effects_resolved: true,
                },
            ) if outcome != Outcome::Ambiguous => Some(outcome),
            (Expected::Push(prepared), Terminal::Push(terminal)) => {
                match terminal.verified(&prepared) {
                    Ok(outcome) => {
                        self.push_outcome = Some(outcome);
                        Some(outcome)
                    }
                    Err(_) => None,
                }
            }
            (
                Expected::Connector,
                Terminal::Connector {
                    outcome,
                    effects_resolved: true,
                    zero_additional_cost: true,
                },
            ) if outcome != Outcome::Ambiguous => {
                self.connector_outcome = Some(outcome);
                Some(outcome)
            }
            (Expected::Native(prepared), Terminal::Native(terminal)) => {
                match terminal.verified(&prepared) {
                    Ok(terminal) => {
                        self.native_terminal = Some(terminal);
                        Some(terminal.outcome)
                    }
                    Err(_) => None,
                }
            }
            _ => None,
        };
        match outcome {
            Some(outcome) => {
                self.accepted = Some(AcceptedFlight {
                    grant: flight.grant,
                    deadline_ms: flight.deadline_ms,
                    stop: flight.stop,
                });
                Ok(outcome)
            }
            None => {
                self.broker.interrupt(now, &d.grant())?;
                Err(JournalError::Broker(Error::Evidence))
            }
        }
    }

    pub async fn finish(
        &mut self,
        now: u64,
        d: Dispatch,
        result: ResultMetadata,
        live: &Live,
    ) -> Result<(), JournalError> {
        self.same_live(&d.grant())?;
        if self.flight.is_some()
            || (self.hold.as_ref().is_some_and(|h|h.git_inventory.is_some())
                && self.accepted.is_none())
        {
            return Err(JournalError::Busy);
        }
        if self.accepted.as_ref().is_some_and(|accepted| {
            accepted.grant != d.grant() || now >= accepted.deadline_ms
                || accepted.stop.expired() || accepted.stop.requested()
        }) {
            self.interrupt(now, &d.grant())?;
            return Err(JournalError::Broker(Error::Evidence));
        }
        if matches!(&d.access().operation, Operation::Git(op) if op.action == super::GitAction::Push)
            && self.push_outcome != Some(result.outcome)
        {
            self.interrupt(now, &d.grant())?;
            return Err(JournalError::Broker(Error::Evidence));
        }
        if matches!(&d.access().operation, Operation::Connector(_))
            && (self.connector_outcome != Some(result.outcome) || !result.zero_additional_cost)
        {
            self.interrupt(now, &d.grant())?;
            return Err(JournalError::Broker(Error::Evidence));
        }
        if matches!(&d.access().operation, Operation::Native(_))
            && !self.native_terminal.is_some_and(|t| {
                t.outcome == result.outcome
                    && t.tokens == result.tokens
                    && t.zero_additional_cost == result.zero_additional_cost
                    && t.effects_resolved == result.effects_resolved
            })
        {
            self.interrupt(now, &d.grant())?;
            return Err(JournalError::Broker(Error::Evidence));
        }
        let result = self.broker.finish(now, d, result, live);
        self.signal_stops();
        result?;
        // Retain hold until the consumer and (if used) vault are finalized.
        self.persist().await
    }

    /// One-shot principal-side Git dispatch. Only an authenticated host
    /// registry may supply the resolved target and adapter observation.
    /// The persisted dispatch hold already exists before the adapter call.
    /// The caller must obtain a fresh clock/live observation to complete
    /// the operation; no successful remote receipt is created here.
    pub fn execute_git(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        repository: &super::git_adapter::Repository,
        request: &super::git_adapter::Request,
        host: &super::git_adapter::HostObservation,
        adapter: &mut impl super::git_adapter::LocalGitAdapter,
    ) -> Result<Outcome, JournalError> {
        self.same_live(&d.grant())?;
        self.broker.revalidate(now, d, live)?;
        let prepared = match super::git_adapter::prepare(now, d, repository, request, host) {
            Ok(p) => p,
            Err(_) => {
                self.broker.interrupt(now, &d.grant())?;
                return Err(JournalError::Broker(Error::Denied));
            }
        };
        if self.hold.as_ref().is_some_and(|h| h.vault_use || h.git_inventory.is_some()) {
            return Err(JournalError::Busy);
        }
        // Reuse the local one-shot effect latch: neither the Git adapter
        // nor the secret consumer may start a second effect for this grant.
        if !self.broker.claim_local_secret(now, d)? {
            return Err(JournalError::Broker(Error::State));
        }
        let outcome = adapter.execute(&prepared);
        if outcome == Outcome::Ambiguous {
            self.broker.interrupt(now, &d.grant())?;
        }
        Ok(outcome)
    }

    /// Build a finite, non-secret wire projection and commit its exact
    /// length/digest through the normal durable completion gate. No raw
    /// adapter output is accepted. An invalid completion retains uncertainty.
    pub async fn complete_remote(
        &mut self,
        now: u64,
        d: Dispatch,
        evidence: EvidenceId,
        completion: super::remote_result::Completion,
        live: &Live,
    ) -> Result<super::remote_result::PendingReceipt, JournalError> {
        self.same_live(&d.grant())?;
        let (receipt, metadata) =
            match super::remote_result::PendingReceipt::build(&d, evidence, completion) {
                Ok(value) => value,
                Err(error) => {
                    self.broker.interrupt(now, &d.grant())?;
                    return Err(error.into());
                }
            };
        self.finish(now, d, metadata, live).await?;
        Ok(receipt)
    }

    /// Consume the local receipt only after both journals (if applicable)
    /// have been closed. Recheck exact authenticated audience, live scope,
    /// freshness, deadline and revocations. This synchronous boundary must
    /// be serialized with the actual authenticated transport send by F19.
    /// No automatic replay, including when a send fails or is ambiguous.
    pub fn publish_remote(
        &mut self,
        now: u64,
        receipt: super::remote_result::PendingReceipt,
        authenticated: Node,
        live: &Live,
    ) -> Result<Vec<u8>, JournalError> {
        self.ready()?;
        self.broker.advance(now)?;
        let grant = receipt.grant;
        if grant.audience != authenticated || now >= receipt.deadline_ms {
            return Err(JournalError::Broker(Error::Scope));
        }
        let entry = self
            .broker
            .entries
            .get(&grant.id)
            .filter(|e| e.grant == grant)
            .ok_or(JournalError::Broker(Error::Stale))?;
        if !matches!(
            entry.phase,
            Phase::Completed | Phase::Failed | Phase::Cancelled
        ) {
            return Err(JournalError::Recovery);
        }
        self.broker.preflight(&entry.review.access, live)?;
        Broker::check_observation(entry, live)?;
        let audit = self
            .broker
            .audit
            .iter()
            .rev()
            .find(|a| a.grant_id == grant.id && a.phase == entry.phase)
            .ok_or(JournalError::Recovery)?;
        if audit.result_sha256 != Some(receipt.digest)
            || audit.result_bytes != Some(receipt.payload.len() as u64)
        {
            return Err(JournalError::Invalid);
        }
        Ok(receipt.payload)
    }

    pub fn interrupt(&mut self, now: u64, grant: &Grant) -> Result<(), JournalError> {
        self.healthy()?;
        let result = self.broker.interrupt(now, grant);
        self.signal_stops();
        Ok(result?)
    }

    /// A physical registered stop can arrive with no collector left.
    /// Record the interruption once, with the original hold intact.
    /// A repeated maintenance tick never writes another checkpoint for
    /// the same already-Unknown effect.
    pub(crate) async fn record_registered_stop(
        &mut self,
        now: u64,
        grant: &Grant,
    ) -> Result<(), JournalError> {
        self.same_live(grant)?;
        match self.broker.phase(grant) {
            Some(Phase::Dispatched) => {
                self.interrupt(now, grant)?;
                self.persist().await
            }
            Some(Phase::Unknown) => Ok(()),
            _ => Err(JournalError::Recovery),
        }
    }

    pub fn advance(&mut self, now: u64) -> Result<(), JournalError> {
        self.healthy()?;
        let result = self.broker.advance(now);
        self.signal_stops();
        Ok(result?)
    }

    pub async fn reconcile_live(
        &mut self,
        now: u64,
        grant: &Grant,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        zero_additional_cost: bool,
    ) -> Result<(), JournalError> {
        self.reconcile_live_checked(now,grant,evidence,confirmed,effects_resolved,
            zero_additional_cost,false).await
    }

    /// Only the registered host recovery path can establish that the
    /// original physical supervisor has finished its cleanup.
    pub(super) async fn reconcile_live_checked(
        &mut self,now:u64,grant:&Grant,evidence:EvidenceId,confirmed:bool,
        effects_resolved:bool,zero_additional_cost:bool,physical_git_recovered:bool,
    )->Result<(),JournalError>{
        self.same_live(grant)?;
        let retire=self.hold.as_ref().filter(|h|h.git_inventory.is_some() && h.vault_use)
            .map(|h|h.locator);
        if self.hold.as_ref().is_some_and(|h|h.git_inventory.is_some())
            && !physical_git_recovered
        {return Err(JournalError::Recovery);}
        if let Some(locator)=retire {
            if self.broker.revoked_credentials.len()>=MAX_REVOCATIONS
                && !self.broker.revoked_credentials.contains(&locator){
                return Err(JournalError::Recovery);
            }
        }
        self.broker.reconcile(
            now,
            grant,
            evidence,
            confirmed,
            effects_resolved,
            zero_additional_cost,
        )?;
        // Same authority CAS records the Reconciled phase and locator
        // tombstone, before any vault quarantine can clear its intent.
        if let Some(locator)=retire{self.broker.revoke_credential(now,locator)?;}
        self.persist().await
    }

    #[cfg(target_os="linux")]
    pub(super) async fn close_reconciled_git<B:OsStore>(
        &mut self,vault:&mut DurableVault<B>,now:u64,grant:&Grant,
        effect:&super::recovery::Effect,evidence:EvidenceId,
    )->Result<(),JournalError>{
        self.check_pair(vault)?;
        self.terminal(grant)?;
        if self.broker.phase(grant)!=Some(Phase::Reconciled)
            || !effect.vault_use || !self.locator_revoked(effect.locator)
            || self.live_custodied_git_effect(grant)?.as_ref()!=Some(effect)
        {return Err(JournalError::Recovery);}
        vault.quarantine_live_git_use(now,&self.broker,grant,effect,evidence)
            .await.map_err(|_|JournalError::Vault)?;
        self.clear().await
    }

    fn terminal(&self, grant: &Grant) -> Result<(), JournalError> {
        self.same_live(grant)?;
        if !matches!(
            self.broker.phase(grant),
            Some(Phase::Completed | Phase::Failed | Phase::Cancelled | Phase::Reconciled)
        ) {
            return Err(JournalError::Recovery);
        }
        Ok(())
    }

    pub async fn release(&mut self, grant: &Grant) -> Result<(), JournalError> {
        self.terminal(grant)?;
        if self.hold.as_ref().is_some_and(|h| h.vault_use) {
            return Err(JournalError::Vault);
        }
        self.clear().await
    }

    pub async fn release_vault<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        grant: &Grant,
    ) -> Result<(), JournalError> {
        self.check_pair(vault)?;
        self.terminal(grant)?;
        if !self.hold.as_ref().is_some_and(|h| h.vault_use)
            || (self.broker.phase(grant)==Some(Phase::Reconciled)
                && self.hold.as_ref().is_some_and(|h|h.git_inventory.is_some())) {
            // Custodied recovery must quarantine, not finish a normal
            // Use. A generic caller cannot bypass that close.
            return Err(JournalError::Vault);
        }
        {
            let mut stop_on_failure = super::supervised::StopOnFailure(self.stop_source());
            vault
                .finish_use(&self.broker, grant)
                .await
                .map_err(|_| JournalError::Vault)?;
            stop_on_failure.0 = None;
        }
        self.clear().await
    }

    async fn clear(&mut self) -> Result<(), JournalError> {
        self.hold = None;
        self.live = None;
        self.connector_outcome = None;
        self.push_outcome = None;
        self.native_terminal = None;
        self.flight = None;
        // Keep the accepted source armed across the final CAS. A
        // cancelled/failed write must still stop the physical consumer.
        self.persist().await?;
        if let Some(mut accepted) = self.accepted.take() {
            if matches!(self.broker.phase(&accepted.grant),
                Some(Phase::Completed | Phase::Failed | Phase::Cancelled))
            {
                if accepted.stop.requested() || accepted.stop.expired() {
                    // The durable effect may already be terminal, but no
                    // receipt may escape this uncertain close.
                    self.poisoned = true;
                    return Err(JournalError::Recovery);
                }
                accepted.stop.disarm();
            }
            // Reconciled/failed recovery drops the armed stop source.
        }
        Ok(())
    }

    /// Recovery never restarts the previous operation. The host must prove
    /// all old effects stopped, vault intent resolved (if any), and no
    /// additional cost for native operations. Evidence ID is single use.
    pub async fn reconcile_recovered(
        &mut self,
        now: u64,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        vault_resolved: bool,
        zero_additional_cost: bool,
    ) -> Result<(), JournalError> {
        self.reconcile_recovered_checked(now, evidence, confirmed, effects_resolved,
            vault_resolved, zero_additional_cost, None).await
    }

    /// The composed recovery session is the only caller that can supply
    /// the exact physically cleared inventory. Legacy direct recovery
    /// must never bypass the additional physical cleanup requirement.
    pub(super) async fn reconcile_recovered_checked(
        &mut self,
        now: u64,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        vault_resolved: bool,
        zero_additional_cost: bool,
        cleared_inventory: Option<&super::recovery::LinuxGitInventory>,
    ) -> Result<(), JournalError> {
        self.healthy()?;
        let h = self.hold.as_ref().ok_or(JournalError::Recovery)?;
        if self.live.is_some()
            || h.git_inventory.as_ref() != cleared_inventory
            || !confirmed
            || !effects_resolved
            || (h.vault_use && !vault_resolved)
            || (matches!(
                h.service.service(),
                Service::NativeProvider | Service::Connector
            ) && !zero_additional_cost)
            || self.broker.evidence.contains(evidence.as_str())
            || self.broker.evidence.len() >= MAX_EVIDENCE
        {
            return Err(JournalError::Recovery);
        }
        self.broker.advance(now)?;
        // The interrupted locator cannot silently be reused after recovery.
        self.broker.revoke_credential(now, h.locator)?;
        self.broker.evidence.insert(evidence.as_str().to_owned());
        self.clear().await
    }

    pub async fn revoke_node(&mut self, now: u64, node: Hash) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        let stops = self.broker.revoke_node(now, node)?;
        self.persist().await?;
        Ok(stops)
    }
    pub async fn revoke_credential(
        &mut self,
        now: u64,
        id: Hash,
    ) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        let stops = self.broker.revoke_credential(now, id)?;
        self.persist().await?;
        Ok(stops)
    }
    pub async fn revoke_job(&mut self, now: u64, job: &JobId) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        let stops = self.broker.revoke_job(now, job)?;
        self.persist().await?;
        Ok(stops)
    }
    pub async fn revoke_account(
        &mut self,
        now: u64,
        account: &AccountKey,
    ) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        if &account.owner != self.owner() {
            return Err(JournalError::Invalid);
        }
        let stops = self.broker.revoke_account(now, account)?;
        self.persist().await?;
        Ok(stops)
    }

    /// One maintenance tick, driven by the authenticated local host clock.
    /// No background task is spawned. Batch revocation is persisted before
    /// vault metadata; no physical deletion, renewal or external call.
    /// Return all outstanding stops, even ones raised by earlier ticks.
    pub async fn maintenance_tick<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        warning_ms: u64,
    ) -> Result<super::maintenance::Report, JournalError> {
        self.healthy()?;
        self.check_pair(vault)?;
        let expired = vault.expired_slots(now).map_err(|_| JournalError::Vault)?;
        self.broker.advance(now)?;
        let new_count = expired
            .iter()
            .filter(|s| !self.broker.revoked_credentials.contains(&s.locator))
            .count();
        if self
            .broker
            .revoked_credentials
            .len()
            .saturating_add(new_count)
            > MAX_REVOCATIONS
        {
            self.broker.set_available(now, false, false)?;
            self.persist().await?;
            return Err(JournalError::Broker(Error::Limit));
        }
        for slot in &expired {
            if !self.broker.revoked_credentials.contains(&slot.locator) {
                self.broker.revoke_credential(now, slot.locator)?;
            }
        }
        // Do not write an external anchor/SQLite on every idle timer tick.
        // Clock advances in memory; durable effects persist their clock.
        self.signal_stops();
        if new_count != 0 {
            self.persist().await?;
        }
        let deferred = self.hold.is_some() || vault.pending().is_some();
        if !deferred {
            vault
                .mark_expired_batch(now, &expired)
                .await
                .map_err(|_| JournalError::Vault)?;
        }
        let statuses = vault
            .inspect(now, warning_ms)
            .map_err(|_| JournalError::Vault)?;
        let mut next = statuses
            .iter()
            .filter(|s| {
                matches!(
                    s.health,
                    crate::credential_vault::lifecycle::Health::Active
                        | crate::credential_vault::lifecycle::Health::Expiring
                )
            })
            .map(|s| s.slot.expires_ms)
            .min();
        for entry in self.broker.entries.values() {
            let deadline = match entry.phase {
                Phase::Issued => Some(entry.grant.expires_ms),
                Phase::Dispatched => Some(
                    entry
                        .live_deadline
                        .min(entry.effect_deadline.unwrap_or(entry.live_deadline)),
                ),
                _ => None,
            };
            if let Some(deadline) = deadline {
                next = Some(next.map_or(deadline, |n| n.min(deadline)));
            }
        }
        Ok(super::maintenance::Report {
            expired_count: expired.len(),
            deferred,
            stop_required: self.broker.stop_required(),
            next_deadline_ms: next,
            available: self.available(),
        })
    }

    /// Persist expiry at the authority even if a dispatched effect still
    /// requires stopping. Never physically delete while it is unresolved.
    /// Metadata marking can be deferred until the vault intent is cleared.
    pub async fn expire_vault<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        slot: &Slot,
    ) -> Result<Vec<Grant>, JournalError> {
        self.healthy()?;
        self.check_pair(vault)?;
        vault
            .check_expiry(now, slot)
            .map_err(|_| JournalError::Vault)?;
        let stops = self.revoke_credential(now, slot.locator).await?;
        if self.hold.is_none() && vault.pending().is_none() {
            vault
                .mark_expired(now, slot)
                .await
                .map_err(|_| JournalError::Vault)?;
        }
        Ok(stops)
    }

    /// Explicit local replacement or renewal of Git/connector custody.
    /// No atomic cross-store transaction is claimed: a crash can leave a
    /// safe gap with neither credential active. Each OS effect has its own
    /// durable intent; ambiguous effects require reconciliation, not replay.
    /// A known-deleted old slot can be used to resume with newly supplied
    /// secret bytes and a fresh explicit confirmation.
    pub async fn rotate_vault<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        old: &Slot,
        new: Slot,
        secret: crate::credential_vault::Secret,
        mode: crate::credential_vault::lifecycle::Rotation,
        confirmed: bool,
    ) -> Result<(), JournalError> {
        self.ready()?;
        self.check_pair(vault)?;
        self.broker.advance(now)?;
        if !confirmed
            || self
                .broker
                .revoked_accounts
                .contains(&account_index(&old.account))
            || self.broker.revoked_credentials.contains(&new.locator)
            || self.broker.locator_accounts.contains_key(&new.locator)
        {
            return Err(JournalError::Invalid);
        }
        vault
            .check_rotation(now, old, &new, mode)
            .map_err(|_| JournalError::Vault)?;
        self.revoke_credential(now, old.locator).await?;
        vault
            .remove(now, &mut self.broker, old, true)
            .await
            .map_err(|_| JournalError::Vault)?;
        // Do not write the replacement until physical removal (or verified
        // NotFound) and its tombstone have both committed successfully.
        vault
            .create(now, new, secret, true)
            .await
            .map_err(|_| JournalError::Vault)
    }

    /// Durable global revocation precedes the vault's own deletion intent.
    pub async fn remove_vault<B: OsStore>(
        &mut self,
        vault: &mut DurableVault<B>,
        now: u64,
        slot: &Slot,
        confirmed: bool,
    ) -> Result<(), JournalError> {
        self.healthy()?;
        self.check_pair(vault)?;
        if !confirmed || vault.state(slot).is_none() {
            return Err(JournalError::Invalid);
        }
        self.revoke_credential(now, slot.locator).await?;
        self.ready()?;
        vault
            .remove(now, &mut self.broker, slot, true)
            .await
            .map_err(|_| JournalError::Vault)
    }
}
