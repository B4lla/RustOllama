//! SQLite metadata journal for local credential effects. The host supplies
//! its already leased, private pool and authenticated owner/expected revision.
//! The candidate migration is deliberately not auto-applied by this module.
//! No secret bytes or grant nonce are serialized here.
use super::{
    Broker, CredentialRef, Dispatch, Hash, Live, MAX_SLOTS, OsStore, Purpose, Record, Secret, Slot,
    State, Vault,
};
use crate::{
    AccountId, AccountKey, ProviderId,
    credential_broker::{Grant, Phase},
};
use ai_domain::{EvidenceId, OwnerId};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, BTreeSet};

const MAX_SNAPSHOT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Vault(super::Error),
    Storage,
    Stale,
    Invalid,
    Busy,
    Recovery,
    Poisoned,
    Anchor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentKind {
    Create,
    Use,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Git,
    Connector,
    NativeProvider,
}

impl From<Purpose> for Kind {
    fn from(p: Purpose) -> Self {
        match p {
            Purpose::Git => Self::Git,
            Purpose::Connector => Self::Connector,
            Purpose::NativeProvider => Self::NativeProvider,
        }
    }
}
impl From<Kind> for Purpose {
    fn from(p: Kind) -> Self {
        match p {
            Kind::Git => Self::Git,
            Kind::Connector => Self::Connector,
            Kind::NativeProvider => Self::NativeProvider,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotWire {
    locator: Hash,
    generation: u64,
    owner: String,
    provider: String,
    account: String,
    purpose: Kind,
    expires_ms: u64,
}

impl From<&Slot> for SlotWire {
    fn from(s: &Slot) -> Self {
        Self {
            locator: s.locator,
            generation: s.generation,
            owner: s.account.owner.as_str().to_owned(),
            provider: s.account.provider.as_str().to_owned(),
            account: s.account.account.as_str().to_owned(),
            purpose: s.purpose.into(),
            expires_ms: s.expires_ms,
        }
    }
}
impl SlotWire {
    fn checked(&self, owner: &OwnerId) -> Result<Slot, Error> {
        if self.owner != owner.as_str()
            || self.locator == [0; 32]
            || self.generation == 0
            || self.expires_ms == 0
        {
            return Err(Error::Invalid);
        }
        Ok(Slot {
            locator: self.locator,
            generation: self.generation,
            account: AccountKey {
                owner: owner.clone(),
                provider: ProviderId::parse(&self.provider).map_err(|_| Error::Invalid)?,
                account: AccountId::parse(&self.account).map_err(|_| Error::Invalid)?,
            },
            purpose: self.purpose.into(),
            expires_ms: self.expires_ms,
        })
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    Active,
    Revoked,
    Uncertain,
    Deleted,
}
impl From<State> for Status {
    fn from(s: State) -> Self {
        match s {
            State::Pending => Self::Pending,
            State::Active => Self::Active,
            State::Revoked => Self::Revoked,
            State::Uncertain => Self::Uncertain,
            State::Deleted => Self::Deleted,
        }
    }
}
impl From<Status> for State {
    fn from(s: Status) -> Self {
        match s {
            Status::Pending => Self::Pending,
            Status::Active => Self::Active,
            Status::Revoked => Self::Revoked,
            Status::Uncertain => Self::Uncertain,
            Status::Deleted => Self::Deleted,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    slot: SlotWire,
    state: Status,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    kind: IntentKind,
    slot: SlotWire,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    clock_ms: u64,
    rows: Vec<Row>,
    pending: Option<Intent>,
    last_recovery: Option<String>,
}

impl Snapshot {
    fn from_vault<B>(
        vault: &Vault<B>,
        pending: Option<Intent>,
        last_recovery: Option<String>,
    ) -> Self {
        Self {
            version: 1,
            clock_ms: vault.now,
            rows: vault
                .records
                .values()
                .map(|r| Row {
                    slot: (&r.slot).into(),
                    state: r.state.into(),
                })
                .collect(),
            pending,
            last_recovery,
        }
    }

    fn validate(&self, owner: &OwnerId) -> Result<BTreeMap<Hash, Record>, Error> {
        if self.version != 1 || self.rows.len() > MAX_SLOTS {
            return Err(Error::Invalid);
        }
        if let Some(id) = &self.last_recovery {
            EvidenceId::parse(id).map_err(|_| Error::Invalid)?;
        }
        let mut records = BTreeMap::new();
        let mut generations = BTreeSet::new();
        let mut live_accounts = BTreeSet::new();
        let key = |slot: &SlotWire| {
            (
                slot.provider.clone(),
                slot.account.clone(),
                match slot.purpose {
                    Kind::Git => 0u8,
                    Kind::Connector => 1,
                    Kind::NativeProvider => 2,
                },
            )
        };
        for row in &self.rows {
            let slot = row.slot.checked(owner)?;
            let state: State = row.state.into();
            let account = key(&row.slot);
            if !generations.insert((account.clone(), slot.generation))
                || (state != State::Deleted && !live_accounts.insert(account))
            {
                return Err(Error::Invalid);
            }
            if state == State::Pending && self.pending.is_none() {
                return Err(Error::Invalid);
            }
            if records
                .insert(slot.locator, Record { slot, state })
                .is_some()
            {
                return Err(Error::Invalid);
            }
        }
        for r in records.values().filter(|r| r.state != State::Deleted) {
            if records.values().any(|other| {
                other.slot.account == r.slot.account
                    && other.slot.purpose == r.slot.purpose
                    && other.slot.generation > r.slot.generation
            }) {
                return Err(Error::Invalid);
            }
        }
        if let Some(intent) = &self.pending {
            let s = intent.slot.checked(owner)?;
            match records.get(&s.locator) {
                Some(r) if r.slot == s && r.state != State::Deleted => {}
                None if intent.kind == IntentKind::Create
                    && records.len() < MAX_SLOTS
                    && !live_accounts.contains(&key(&intent.slot))
                    && !records.values().any(|r| {
                        r.slot.account == s.account
                            && r.slot.purpose == s.purpose
                            && r.slot.generation >= s.generation
                    }) => {}
                _ => return Err(Error::Invalid),
            }
        }
        Ok(records)
    }

    fn encode(&self, owner: &OwnerId) -> Result<String, Error> {
        self.validate(owner)?;
        let value = serde_json::to_string(self).map_err(|_| Error::Invalid)?;
        if value.len() > MAX_SNAPSHOT {
            return Err(Error::Invalid);
        }
        Ok(value)
    }

    fn decode(value: &str, owner: &OwnerId) -> Result<Self, Error> {
        if value.len() > MAX_SNAPSHOT {
            return Err(Error::Invalid);
        }
        let snapshot: Self = serde_json::from_str(value).map_err(|_| Error::Invalid)?;
        snapshot.validate(owner)?;
        Ok(snapshot)
    }
}

/// A single owner-scoped row. The DB lease, owner identity and rollback
/// anchor must come from the trusted F01 host, not from caller/IPC data.
pub struct SqliteJournal {
    pool: SqlitePool,
    owner: OwnerId,
    anchor: Option<crate::credential_broker::anchor::Binding>,
}

impl SqliteJournal {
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
        anchor: crate::credential_broker::anchor::Binding,
    ) -> Result<Self, Error> {
        if !anchor.matches(&owner, crate::credential_broker::anchor::Kind::Vault) {
            return Err(Error::Anchor);
        }
        Ok(Self {
            pool,
            owner,
            anchor: Some(anchor),
        })
    }

    async fn load_raw(&self) -> Result<(u64, String), Error> {
        // Bound the fetched payload even for a corrupt database.
        let row: Option<(i64, String)> = sqlx::query_as(
            "SELECT revision,snapshot FROM credential_registry WHERE owner_id=? AND length(CAST(snapshot AS BLOB))<=?")
            .bind(self.owner.as_str()).bind(MAX_SNAPSHOT as i64).fetch_optional(&self.pool).await.map_err(|_| Error::Storage)?;
        let (revision, value) = row.ok_or(Error::Invalid)?;
        Ok((u64::try_from(revision).map_err(|_| Error::Invalid)?, value))
    }

    async fn load(&self) -> Result<(u64, Snapshot), Error> {
        let (revision, value) = self.load_raw().await?;
        if let Some(anchor) = &self.anchor {
            anchor.verify(revision, &value).map_err(|_| Error::Anchor)?;
        }
        Ok((revision, Snapshot::decode(&value, &self.owner)?))
    }

    /// Authenticate and decode the persisted registry without opening the
    /// OS credential store. Rechecked by DurableVault::open.
    pub(crate) async fn preflight(&self, expected_revision: u64, now: u64) -> Result<(), Error> {
        if self.anchor.is_none() {
            return Err(Error::Anchor);
        }
        let (revision, snapshot) = self.load().await?;
        if revision != expected_revision || now < snapshot.clock_ms {
            return Err(Error::Stale);
        }
        snapshot.validate(&self.owner)?;
        Ok(())
    }

    async fn insert(&self, snapshot: &Snapshot) -> Result<(), Error> {
        let value = snapshot.encode(&self.owner)?;
        if let Some(anchor) = &self.anchor {
            let exists: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM credential_registry WHERE owner_id=?")
                    .bind(self.owner.as_str())
                    .fetch_one(&self.pool)
                    .await
                    .map_err(|_| Error::Storage)?;
            if exists != 0 {
                return Err(Error::Stale);
            }
            anchor.provision(&value).map_err(|_| Error::Anchor)?;
        }
        let result = sqlx::query("INSERT INTO credential_registry(owner_id,revision,snapshot) VALUES (?,0,?) ON CONFLICT(owner_id) DO NOTHING")
            .bind(self.owner.as_str()).bind(value).execute(&self.pool).await.map_err(|_| Error::Storage)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }

    async fn save(&self, expected: u64, snapshot: &Snapshot) -> Result<u64, Error> {
        let expected = i64::try_from(expected).map_err(|_| Error::Invalid)?;
        let next = expected.checked_add(1).ok_or(Error::Invalid)?;
        let value = snapshot.encode(&self.owner)?;
        if let Some(anchor) = &self.anchor {
            let (current, raw) = self.load_raw().await?;
            if i64::try_from(current).map_err(|_| Error::Invalid)? != expected {
                return Err(Error::Stale);
            }
            anchor
                .advance(current, &raw, &value)
                .map_err(|_| Error::Anchor)?;
        }
        let result = sqlx::query(
            "UPDATE credential_registry SET revision=?,snapshot=? WHERE owner_id=? AND revision=?",
        )
        .bind(next)
        .bind(value)
        .bind(self.owner.as_str())
        .bind(expected)
        .execute(&self.pool)
        .await
        .map_err(|_| Error::Storage)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(next as u64)
    }
}

/// Serialized local owner only. A durable intent precedes each OS effect.
/// One unresolved intent blocks all new effects, including account changes.
/// No automatic replay, no automatic recovery of in-flight use.
pub struct DurableVault<B> {
    // Drop the journal before the vault releases its host writer guard.
    journal: SqliteJournal,
    vault: Vault<B>,
    revision: u64,
    pending: Option<Intent>,
    live_grant: Option<Grant>,
    last_recovery: Option<String>,
    poisoned: bool,
    recovered: bool,
}

impl<B: OsStore> DurableVault<B> {
    /// Explicit provisioning only. An existing row is never overwritten.
    pub async fn initialize(backend: B, journal: SqliteJournal, now: u64) -> Result<Self, Error> {
        let vault = Vault::new(backend, now);
        journal
            .insert(&Snapshot::from_vault(&vault, None, None))
            .await?;
        Ok(Self {
            vault,
            journal,
            revision: 0,
            pending: None,
            live_grant: None,
            last_recovery: None,
            poisoned: false,
            recovered: false,
        })
    }

    /// The expected revision must be obtained from a trusted external
    /// checkpoint; reading it from the same DB cannot detect rollback.
    /// F01 still needs to provide a durable authenticated anchor.
    pub async fn open(
        backend: B,
        journal: SqliteJournal,
        expected_revision: u64,
        now: u64,
    ) -> Result<Self, Error> {
        let (revision, snapshot) = journal.load().await?;
        if revision != expected_revision || now < snapshot.clock_ms {
            return Err(Error::Stale);
        }
        let records = snapshot.validate(&journal.owner)?;
        Ok(Self {
            vault: Vault {
                backend,
                now,
                records,
            },
            journal,
            revision,
            pending: snapshot.pending,
            live_grant: None,
            last_recovery: snapshot.last_recovery,
            poisoned: false,
            recovered: true,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn anchored(&self) -> bool {
        self.journal.anchor.is_some()
    }
    pub(crate) fn installation(&self) -> Option<Hash> {
        self.journal
            .anchor
            .as_ref()
            .map(crate::credential_broker::anchor::Binding::installation)
    }
    pub(crate) async fn verify_current(&self) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        let (revision, _) = self.journal.load().await?;
        if revision != self.revision {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub(crate) fn owner_matches(&self, owner: &OwnerId) -> bool {
        &self.journal.owner == owner
    }
    pub(crate) fn expired_slots(&self, now: u64) -> Result<Vec<Slot>, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if now < self.vault.now {
            return Err(Error::Vault(super::Error::Clock));
        }
        Ok(self
            .vault
            .records
            .values()
            .filter(|r| r.state == State::Active && now >= r.slot.expires_ms)
            .map(|r| r.slot.clone())
            .collect())
    }
    pub(crate) async fn mark_expired_batch(
        &mut self,
        now: u64,
        slots: &[Slot],
    ) -> Result<(), Error> {
        if slots.is_empty() {
            return Ok(());
        }
        self.ready(now, &slots[0])?;
        for slot in slots {
            self.check_expiry(now, slot)?;
        }
        for slot in slots {
            let r = self
                .vault
                .records
                .get_mut(&slot.locator)
                .ok_or(Error::Invalid)?;
            if r.state == State::Active {
                r.state = State::Revoked;
            }
        }
        self.persist().await
    }
    /// Metadata-only owner-local inspection. An uncertain journal is not
    /// presented as usable, even if its pre-crash row had been active.
    pub fn inspect(
        &self,
        now: u64,
        warning_ms: u64,
    ) -> Result<Vec<super::lifecycle::Status>, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if now < self.vault.now {
            return Err(Error::Vault(super::Error::Clock));
        }
        Ok(self
            .vault
            .records
            .values()
            .map(|record| {
                let state = if self.pending.is_some() && record.state == State::Active {
                    State::Uncertain
                } else {
                    record.state
                };
                super::lifecycle::Status::from_state(&record.slot, state, now, warning_ms)
            })
            .collect())
    }

    /// Validate the complete replacement before revoking the old slot.
    /// This does not claim the new OS target; the normal create path checks
    /// it again. A deleted old slot allows explicit recovery of the safe
    /// gap between deletion and creation, never automatic retry.
    pub(crate) fn check_rotation(
        &mut self,
        now: u64,
        old: &Slot,
        new: &Slot,
        mode: super::lifecycle::Rotation,
    ) -> Result<(), Error> {
        self.ready(now, old)?;
        if !super::lifecycle::valid_replacement(old, new, mode, now)
            || !matches!(
                self.vault.state(old),
                Some(State::Active | State::Revoked | State::Deleted)
            )
            || self.vault.records.len() >= MAX_SLOTS
            || self.vault.records.contains_key(&new.locator)
            || self.vault.records.values().any(|r| {
                r.slot.account == old.account
                    && r.slot.purpose == old.purpose
                    && r.slot.locator != old.locator
                    && (r.state != State::Deleted || r.slot.generation >= new.generation)
            })
        {
            return Err(Error::Invalid);
        }
        // Avoid deleting a usable old credential if a new target already
        // exists. The local exclusive host lease is still required.
        match self.vault.backend.read(&new.target()) {
            Err(super::BackendError::NotFound) => Ok(()),
            Ok(bytes) => {
                drop(Secret(bytes));
                Err(Error::Vault(super::Error::Exists))
            }
            Err(_) => Err(Error::Vault(super::Error::Backend)),
        }
    }

    pub(crate) fn check_expiry(&self, now: u64, slot: &Slot) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if now < self.vault.now
            || slot.account.owner != self.journal.owner
            || self.vault.state(slot).is_none()
            || now < slot.expires_ms
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    /// Record a metadata-only revocation. No OS access and no attempt to
    /// clear an existing uncertain effect. Broker revocation must already
    /// be durable before this method is called.
    pub(crate) async fn mark_expired(&mut self, now: u64, slot: &Slot) -> Result<(), Error> {
        self.ready(now, slot)?;
        self.check_expiry(now, slot)?;
        let record = self
            .vault
            .records
            .get_mut(&slot.locator)
            .ok_or(Error::Invalid)?;
        match record.state {
            State::Deleted | State::Revoked => return Ok(()),
            State::Active => record.state = State::Revoked,
            State::Pending | State::Uncertain => return Err(Error::Recovery),
        }
        self.persist().await
    }
    pub fn pending(&self) -> Option<IntentKind> {
        self.pending.as_ref().map(|i| i.kind)
    }

    /// Recovery, unlike ordinary completion, must also work for an
    /// expired or revoked credential. Correlate the actual live intent
    /// without reading the OS store or revalidating it for new use.
    #[cfg(target_os = "linux")]
    pub(crate) fn matches_interrupted_git_use(
        &self,grant:&Grant,effect:&crate::credential_broker::recovery::Effect,
    )->bool{
        if self.poisoned || !effect.vault_use || effect.git_inventory.is_none()
            || effect.service!=crate::credential_broker::Service::Git
            || effect.epoch!=grant.broker_epoch || effect.grant_id!=grant.id
            || effect.account.owner!=self.journal.owner {
            return false;
        }
        let Some(record)=self.vault.records.get(&effect.locator) else {return false;};
        let slot=&record.slot;
        if slot.generation!=effect.generation || slot.account!=effect.account
            || slot.purpose!=Purpose::Git
            || !matches!(record.state,State::Active|State::Revoked|State::Deleted){
            return false;
        }
        match &self.pending {
            // Authority persists its Use dependency first. Failure
            // before the vault intent may leave this exact idle slot.
            None=>self.live_grant.is_none(),
            Some(intent)=>!self.recovered && self.live_grant.as_ref()==Some(grant)
                && intent.kind==IntentKind::Use
                && intent.slot.checked(&self.journal.owner).is_ok_and(|exact| &exact==slot),
        }
    }

    /// Retire the exact Git locator after the authority has durably
    /// reconciled the effect. Do not treat recovery as ordinary Use
    /// completion: it must revoke vault metadata as well as the grant.
    /// No secret read, backend deletion, or creation of a new intent.
    #[cfg(target_os = "linux")]
    pub(crate) async fn quarantine_live_git_use(
        &mut self,now:u64,broker:&Broker,grant:&Grant,
        effect:&crate::credential_broker::recovery::Effect,evidence:EvidenceId,
    )->Result<(),Error>{
        if broker.phase(grant)!=Some(Phase::Reconciled)
            || !self.matches_interrupted_git_use(grant,effect)
            || !self.recovery_evidence_available(&evidence){
            return Err(Error::Recovery);
        }
        self.vault.advance(now).map_err(Error::Vault)?;
        let record=self.vault.records.get_mut(&effect.locator).ok_or(Error::Invalid)?;
        if record.state!=State::Deleted{record.state=State::Revoked;}
        self.last_recovery=Some(evidence.as_str().to_owned());
        self.clear().await
    }
    pub(crate) fn recovered_intent(
        &self,
    ) -> Result<Option<crate::credential_broker::recovery::Intent>, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        match &self.pending {
            None => Ok(None),
            Some(i) if self.recovered && self.live_grant.is_none() => {
                Ok(Some(crate::credential_broker::recovery::Intent {
                    kind: i.kind,
                    slot: i.slot.checked(&self.journal.owner)?,
                }))
            }
            _ => Err(Error::Recovery),
        }
    }
    pub(crate) fn slot_for_locator(&self, locator: Hash) -> Option<Slot> {
        self.vault.records.get(&locator).map(|r| r.slot.clone())
    }
    pub(crate) fn recovery_evidence_available(&self, evidence: &EvidenceId) -> bool {
        self.last_recovery.as_deref() != Some(evidence.as_str())
    }
    /// When authority recorded a vault dependency but the Use intent was
    /// not written or was already cleared, retire its exact local slot.
    /// No backend read/write/delete or secret resurrection.
    pub(crate) async fn quarantine_interrupted_slot(
        &mut self,
        now: u64,
        slot: &Slot,
        evidence: EvidenceId,
    ) -> Result<(), Error> {
        if !self.recovered || !self.recovery_evidence_available(&evidence) {
            return Err(Error::Recovery);
        }
        self.ready(now, slot)?;
        let record = self
            .vault
            .records
            .get_mut(&slot.locator)
            .ok_or(Error::Invalid)?;
        if &record.slot != slot {
            return Err(Error::Invalid);
        }
        if matches!(record.state, State::Deleted | State::Revoked) {
            return Ok(());
        }
        if record.state != State::Active {
            return Err(Error::Recovery);
        }
        record.state = State::Revoked;
        self.last_recovery = Some(evidence.as_str().to_owned());
        self.persist().await
    }
    /// Completion may ignore only its own exact in-flight Use intent.
    /// A missing/expired slot, a different grant, or any other intent
    /// fails closed even when a caller asserts credential_current.
    pub(crate) fn current_deadline(&self, credential: &CredentialRef, now: u64) -> Option<u64> {
        if !self.is_current(credential, now) {
            return None;
        }
        self.vault
            .records
            .get(&credential.id)
            .map(|r| r.slot.expires_ms)
    }

    pub(crate) fn current_for_completion(
        &self,
        credential: &CredentialRef,
        grant: &Grant,
        now: u64,
    ) -> bool {
        if self.poisoned
            || credential.account.owner != self.journal.owner
            || !self.vault.is_current(credential, now)
        {
            return false;
        }
        match &self.pending {
            None => true,
            Some(i) => {
                i.kind == IntentKind::Use
                    && i.slot.locator == credential.id
                    && self.live_grant.as_ref() == Some(grant)
            }
        }
    }
    pub fn state(&self, slot: &Slot) -> Option<State> {
        self.vault.state(slot)
    }
    pub fn is_current(&self, credential: &CredentialRef, now: u64) -> bool {
        !self.poisoned
            && self.pending.is_none()
            && credential.account.owner == self.journal.owner
            && self.vault.is_current(credential, now)
    }

    fn ready(&mut self, now: u64, slot: &Slot) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if slot.account.owner != self.journal.owner {
            return Err(Error::Invalid);
        }
        self.vault.advance(now).map_err(Error::Vault)
    }

    async fn persist(&mut self) -> Result<(), Error> {
        let snapshot = Snapshot::from_vault(
            &self.vault,
            self.pending.clone(),
            self.last_recovery.clone(),
        );
        // A cancelled async save can have committed. Poison before the await;
        // never reuse this instance after a cancelled/ambiguous commit.
        self.poisoned = true;
        self.revision = self.journal.save(self.revision, &snapshot).await?;
        self.poisoned = false;
        Ok(())
    }

    async fn begin(&mut self, kind: IntentKind, slot: &Slot) -> Result<(), Error> {
        self.recovered = false;
        self.pending = Some(Intent {
            kind,
            slot: slot.into(),
        });
        self.persist().await
    }

    async fn clear(&mut self) -> Result<(), Error> {
        self.pending = None;
        self.live_grant = None;
        self.persist().await
    }

    pub async fn create(
        &mut self,
        now: u64,
        slot: Slot,
        secret: Secret,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.ready(now, &slot)?;
        if !confirmed
            || !slot.valid(now)
            || self.vault.records.contains_key(&slot.locator)
            || self.vault.records.len() >= MAX_SLOTS
            || self.vault.records.values().any(|r| {
                r.slot.account == slot.account
                    && r.slot.purpose == slot.purpose
                    && (r.state != State::Deleted || r.slot.generation >= slot.generation)
            })
        {
            return Err(Error::Invalid);
        }
        self.begin(IntentKind::Create, &slot).await?;
        match self.vault.create(now, slot, secret, true) {
            Ok(()) => self.clear().await,
            Err(error) => {
                // Initial snapshot retains the intent even if the OS wrote
                // successfully but returned an error. Reconcile, never retry.
                Err(Error::Vault(error))
            }
        }
    }

    pub async fn use_secret(
        &mut self,
        now: u64,
        broker: &mut Broker,
        dispatch: &Dispatch,
        live: &Live,
        consume: impl FnOnce(&[u8]) -> Result<(), ()>,
    ) -> Result<(), Error> {
        let reference = &dispatch.access().credential;
        let slot = self
            .vault
            .records
            .get(&reference.id)
            .ok_or(Error::Invalid)?
            .slot
            .clone();
        self.ready(now, &slot)?;
        if !self.vault.is_current(reference, now) {
            return Err(Error::Invalid);
        }
        broker
            .revalidate(now, dispatch, live)
            .map_err(|_| Error::Vault(super::Error::Broker))?;
        self.begin(IntentKind::Use, &slot).await?;
        self.live_grant = Some(dispatch.grant());
        self.vault
            .with_dispatched_secret(now, broker, dispatch, live, consume)
            .map_err(Error::Vault)
    }

    /// Finish the journal only after the same broker has proved a terminal
    /// outcome. An Unknown effect is never cleared by a caller boolean.
    pub async fn finish_use(&mut self, broker: &Broker, grant: &Grant) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if self.pending() != Some(IntentKind::Use)
            || self.live_grant.as_ref() != Some(grant)
            || !matches!(
                broker.phase(grant),
                Some(Phase::Completed | Phase::Failed | Phase::Cancelled | Phase::Reconciled)
            )
        {
            return Err(Error::Recovery);
        }
        self.clear().await
    }

    pub async fn remove(
        &mut self,
        now: u64,
        broker: &mut Broker,
        slot: &Slot,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.ready(now, slot)?;
        if !confirmed {
            return Err(Error::Invalid);
        }
        match self.vault.state(slot) {
            Some(State::Deleted) => return Ok(()),
            Some(_) => {}
            None => return Err(Error::Invalid),
        }
        // Journal the revoked state BEFORE deletion. If it is not safe to
        // persist, no physical delete is attempted.
        let record = self
            .vault
            .records
            .get_mut(&slot.locator)
            .ok_or(Error::Invalid)?;
        record.state = State::Revoked;
        self.begin(IntentKind::Delete, slot).await?;
        match self.vault.remove(now, broker, slot, true) {
            Ok(()) => self.clear().await,
            Err(error) => Err(Error::Vault(error)),
        }
    }

    /// A recovered intent must never resurrect the original credential.
    /// Host must prove all old effects stopped, locator ownership and zero
    /// additional cost for native provider. This is not a remote endpoint.
    /// On a live Use, finish_use requires the actual broker instead.
    pub async fn quarantine_recovered(
        &mut self,
        now: u64,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        locator_owned: bool,
        zero_additional_cost: bool,
    ) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if !self.recovered
            || self.live_grant.is_some()
            || !confirmed
            || !effects_resolved
            || !locator_owned
            || self.last_recovery.as_deref() == Some(evidence.as_str())
        {
            return Err(Error::Recovery);
        }
        self.vault.advance(now).map_err(Error::Vault)?;
        let intent = self.pending.as_ref().ok_or(Error::Recovery)?;
        let slot = intent.slot.checked(&self.journal.owner)?;
        if matches!(slot.purpose, Purpose::NativeProvider | Purpose::Connector)
            && !zero_additional_cost
        {
            return Err(Error::Recovery);
        }
        self.vault.records.insert(
            slot.locator,
            Record {
                slot,
                state: State::Revoked,
            },
        );
        self.last_recovery = Some(evidence.as_str().to_owned());
        self.clear().await
    }
}
