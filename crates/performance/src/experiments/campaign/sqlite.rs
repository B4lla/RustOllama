//! Optional SQLx adapter over the instance's existing SQLite pool. Schema is
//! owned by the central migration process; this module never creates a DB.
//! A single authenticated daemon owner must hold the global instance lease.
use super::{Capability, Eligible, Manifest, Review, capacity, codec, integration, registry};
use crate::transport::Digest;
use sqlx::SqlitePool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Conflict,
    Corrupt,
    Uncertain,
    Storage,
    ReloadRequired,
    Journal(registry::Error),
    Codec(codec::Error),
}
impl From<codec::Error> for Error {
    fn from(e: codec::Error) -> Self {
        Self::Codec(e)
    }
}
impl From<registry::Error> for Error {
    fn from(e: registry::Error) -> Self {
        Self::Journal(e)
    }
}
fn integer(v: u64) -> Result<i64, Error> {
    i64::try_from(v).map_err(|_| Error::Invalid)
}
fn positive(v: i64) -> Result<u64, Error> {
    u64::try_from(v).map_err(|_| Error::Corrupt)
}
fn digest(v: Vec<u8>) -> Result<Digest, Error> {
    v.try_into().map_err(|_| Error::Corrupt)
}

/// Internal staging, never exposed as a durable Store. No returned admission
/// may escape until the SQLite transaction has committed.
struct Staging {
    events: Vec<registry::Event>,
    committed: usize,
}
impl registry::Store for Staging {
    fn load(&mut self, max: usize) -> Result<Vec<registry::Event>, registry::StoreError> {
        if self.events.len() > max {
            return Err(registry::StoreError::Corrupt);
        }
        Ok(self.events.clone())
    }
    fn append(
        &mut self,
        expected: u64,
        event: registry::Event,
    ) -> Result<(), registry::StoreError> {
        if self.events.len() as u64 != expected {
            return Err(registry::StoreError::Conflict);
        }
        if self.events.len() >= registry::MAX_EVENTS {
            return Err(registry::StoreError::Unavailable);
        }
        self.events.push(event);
        Ok(())
    }
}

async fn read_journal(pool: &SqlitePool, scope: Digest) -> Result<Staging, Error> {
    let mut tx = pool.begin().await.map_err(|_| Error::Storage)?;
    let head: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM f24_journal_heads WHERE scope=?")
            .bind(scope.as_slice())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| Error::Storage)?;
    let rows: Vec<(i64, Option<Vec<u8>>, Vec<u8>)> = sqlx::query_as(
        "SELECT revision, CASE WHEN length(payload)<=? THEN payload ELSE NULL END, digest
         FROM f24_journal_events WHERE scope=? ORDER BY revision LIMIT ?",
    )
    .bind(codec::MAX_EVENT_BYTES as i64)
    .bind(scope.as_slice())
    .bind((registry::MAX_EVENTS + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| Error::Storage)?;
    tx.commit().await.map_err(|_| Error::Storage)?;
    let expected = positive(head.unwrap_or(0))?;
    if rows.len() > registry::MAX_EVENTS || rows.len() as u64 != expected {
        return Err(Error::Corrupt);
    }
    let mut events = Vec::with_capacity(rows.len());
    for (revision, bytes, hash) in rows {
        if positive(revision)? != events.len() as u64 + 1 {
            return Err(Error::Corrupt);
        }
        let event = codec::decode_event(scope, &bytes.ok_or(Error::Corrupt)?, digest(hash)?)?;
        if event.revision != revision as u64 {
            return Err(Error::Corrupt);
        }
        events.push(event);
    }
    Ok(Staging {
        committed: events.len(),
        events,
    })
}
async fn flush(pool: &SqlitePool, scope: Digest, s: &mut Staging) -> Result<(), Error> {
    if s.committed == s.events.len() {
        return Ok(());
    }
    let mut encoded = Vec::new();
    for event in &s.events[s.committed..] {
        let bytes = codec::encode_event(scope, *event)?;
        encoded.push((integer(event.revision)?, codec::hash(&bytes), bytes));
    }
    let mut tx = pool.begin().await.map_err(|_| Error::Storage)?;
    sqlx::query(
        "INSERT INTO f24_journal_heads(scope,revision) VALUES(?,0) ON CONFLICT(scope) DO NOTHING",
    )
    .bind(scope.as_slice())
    .execute(&mut *tx)
    .await
    .map_err(|_| Error::Storage)?;
    let changed =
        sqlx::query("UPDATE f24_journal_heads SET revision=? WHERE scope=? AND revision=?")
            .bind(integer(s.events.len() as u64)?)
            .bind(scope.as_slice())
            .bind(integer(s.committed as u64)?)
            .execute(&mut *tx)
            .await
            .map_err(|_| Error::Storage)?
            .rows_affected();
    if changed != 1 {
        return Err(Error::Conflict);
    }
    for (revision, hash, bytes) in encoded {
        sqlx::query(
            "INSERT INTO f24_journal_events(scope,revision,payload,digest) VALUES(?,?,?,?)",
        )
        .bind(scope.as_slice())
        .bind(revision)
        .bind(bytes)
        .bind(hash.as_slice())
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Storage)?;
    }
    tx.commit().await.map_err(|_| Error::Uncertain)?;
    s.committed = s.events.len();
    Ok(())
}
pub struct Journal {
    pool: SqlitePool,
    scope: Digest,
    registry: Option<registry::Registry<Staging>>,
}
impl Journal {
    pub async fn open(pool: SqlitePool, scope: Digest) -> Result<Self, Error> {
        if !super::present(scope) {
            return Err(Error::Scope);
        }
        let staging = read_journal(&pool, scope).await?;
        let mut registry = registry::Registry::open(staging)?;
        // Persist startup quarantine before exposing state to the daemon.
        flush(&pool, scope, registry.store_mut()).await?;
        Ok(Self {
            pool,
            scope,
            registry: Some(registry),
        })
    }
    /// Inspect exact durable states without generating Lost events, creating
    /// heads or modifying the journal. Startup recovery remains separate.
    pub async fn inspect(pool: &SqlitePool, scope: Digest) -> Result<Vec<registry::Entry>, Error> {
        if !super::present(scope) {
            return Err(Error::Scope);
        }
        let staging = read_journal(pool, scope).await?;
        Ok(registry::Registry::inspect(staging)?)
    }

    /// Open for an explicit result registration during a live session.
    /// Unlike startup open(), never commit staged Lost events or expose
    /// a journal containing unresolved admissions. Recovery is separate.
    pub async fn open_quiescent(pool: SqlitePool, scope: Digest) -> Result<Self, Error> {
        if !super::present(scope) {
            return Err(Error::Scope);
        }
        let staging = read_journal(&pool, scope).await?;
        let mut registry = registry::Registry::open(staging)?;
        let staged = registry.store_mut();
        if staged.committed != staged.events.len()
            || registry.entries()?.iter().any(|entry| matches!(entry.state,
                super::State::Admitted | super::State::Stopping | super::State::Unknown))
        {
            return Err(Error::ReloadRequired);
        }
        Ok(Self { pool, scope, registry: Some(registry) })
    }

    pub(super) fn scope(&self) -> Digest {
        self.scope
    }
    pub fn entries(&self) -> Result<&[registry::Entry], Error> {
        self.registry
            .as_ref()
            .ok_or(Error::ReloadRequired)?
            .entries()
            .map_err(Error::Journal)
    }
    fn scoped(&self, m: Manifest) -> Result<(), Error> {
        if m.key.scope != self.scope {
            Err(Error::Scope)
        } else {
            Ok(())
        }
    }
    // Internal only. No user-supplied closure can leak a staged admission.
    async fn apply<T>(
        &mut self,
        f: impl FnOnce(&mut registry::Registry<Staging>) -> Result<T, registry::Error>,
    ) -> Result<T, Error> {
        let mut r = self.registry.take().ok_or(Error::ReloadRequired)?;
        let value = match f(&mut r) {
            Ok(v) => v,
            Err(e) => {
                // A failed append can poison the projection. Do not retain it.
                if r.entries().is_ok() {
                    self.registry = Some(r);
                }
                return Err(Error::Journal(e));
            }
        };
        // Any conflict or failed commit discards the in-memory projection.
        // Cancellation while awaiting also leaves registry=None (fail closed).
        flush(&self.pool, self.scope, r.store_mut()).await?;
        self.registry = Some(r);
        Ok(value)
    }
    pub async fn register_speed(&mut self, id: Digest, e: Eligible) -> Result<(), Error> {
        self.scoped(e.manifest())?;
        self.apply(|r| r.register_speed(id, e)).await
    }
    pub async fn register_capacity(
        &mut self,
        id: Digest,
        e: capacity::Eligible,
    ) -> Result<(), Error> {
        self.scoped(e.manifest())?;
        self.apply(|r| r.register_capacity(id, e)).await
    }
    pub async fn discard(
        &mut self,
        id: Digest,
        m: Manifest,
        evidence: Digest,
        reason: registry::DiscardReason,
    ) -> Result<(), Error> {
        self.scoped(m)?;
        self.apply(|r| r.record_discard(id, m, evidence, reason))
            .await
    }
    /// Host must hold physical F21 reservation and authenticate the exact
    /// review/scheduler receipt. This method only persists reviewed admission.
    pub async fn admit(
        &mut self,
        review: Review,
        current: Manifest,
        support: Capability,
        scheduler_receipt: Digest,
        opt_in: bool,
        now: u64,
    ) -> Result<registry::Admission, Error> {
        self.scoped(current)?;
        self.apply(|r| r.admit(review, current, support, scheduler_receipt, opt_in, now))
            .await
    }
    /// Only the F24 coordinator may use this path: it binds the durable
    /// reservation identity to the admission in the same journal transaction.
    pub(super) async fn admit_reserved(
        &mut self,
        review: Review,
        current: Manifest,
        support: Capability,
        scheduler_receipt: Digest,
        reservation: registry::Reservation,
        now: u64,
    ) -> Result<registry::Admission, Error> {
        self.scoped(current)?;
        self.apply(|r| {
            r.admit_reserved(
                review,
                current,
                support,
                scheduler_receipt,
                reservation,
                now,
            )
        })
        .await
    }
    pub(super) async fn prepare_launch(
        &mut self,
        id: Digest,
        reservation: registry::Reservation,
        launch: Digest,
        at: u64,
    ) -> Result<(), Error> {
        self.apply(|r| r.prepare_launch(id, reservation, launch, at))
            .await
    }
    pub(super) async fn confirm_started(
        &mut self,
        id: Digest,
        launch: Digest,
        execution: Digest,
    ) -> Result<(), Error> {
        self.apply(|r| r.confirm_started(id, launch, execution))
            .await
    }
    pub async fn reject(
        &mut self,
        id: Digest,
        reason: registry::DiscardReason,
        evidence: Digest,
    ) -> Result<(), Error> {
        self.apply(|r| r.reject(id, reason, evidence)).await
    }
    pub async fn stop(&mut self, id: Digest) -> Result<(), Error> {
        self.apply(|r| r.disable(id)).await
    }
    pub async fn lost(&mut self, id: Digest) -> Result<(), Error> {
        self.apply(|r| r.lost(id)).await
    }
    pub async fn rollback(
        &mut self,
        id: Digest,
        stable: Digest,
        cleanup: Digest,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.apply(|r| r.confirm_rollback(id, stable, cleanup, confirmed))
            .await
    }
}
/// Durable settings snapshot; caller supplies one authorized scope and the
/// existing instance pool. Revisions never silently overwrite another writer.
pub async fn save_settings(
    pool: &SqlitePool,
    scope: Digest,
    expected: u64,
    doc: &codec::SettingsDocument,
) -> Result<(), Error> {
    if doc.scope != scope {
        return Err(Error::Scope);
    }
    if expected.checked_add(1) != Some(doc.revision) {
        return Err(Error::Conflict);
    }
    let bytes = codec::encode_settings(doc)?;
    let hash = codec::hash(&bytes);
    let mut tx = pool.begin().await.map_err(|_| Error::Storage)?;
    let changed = if expected == 0 {
        sqlx::query("INSERT INTO f24_settings(scope,revision,payload,digest) VALUES(?,?,?,?) ON CONFLICT(scope) DO NOTHING")
            .bind(scope.as_slice()).bind(integer(doc.revision)?).bind(bytes).bind(hash.as_slice())
            .execute(&mut *tx).await.map_err(|_|Error::Storage)?.rows_affected()
    } else {
        sqlx::query(
            "UPDATE f24_settings SET revision=?,payload=?,digest=? WHERE scope=? AND revision=?",
        )
        .bind(integer(doc.revision)?)
        .bind(bytes)
        .bind(hash.as_slice())
        .bind(scope.as_slice())
        .bind(integer(expected)?)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Storage)?
        .rows_affected()
    };
    if changed != 1 {
        return Err(Error::Conflict);
    }
    tx.commit().await.map_err(|_| Error::Uncertain)
}
pub async fn load_settings(
    pool: &SqlitePool,
    scope: Digest,
) -> Result<Option<(codec::SettingsDocument, integration::Settings)>, Error> {
    if !super::present(scope) {
        return Err(Error::Scope);
    }
    let row:Option<(i64,Option<Vec<u8>>,Vec<u8>)>=sqlx::query_as(
        "SELECT revision,CASE WHEN length(payload)<=? THEN payload ELSE NULL END,digest FROM f24_settings WHERE scope=?")
        .bind(codec::MAX_SETTINGS_BYTES as i64).bind(scope.as_slice())
        .fetch_optional(pool).await.map_err(|_|Error::Storage)?;
    let Some((revision, bytes, hash)) = row else {
        return Ok(None);
    };
    let doc = codec::decode_settings(scope, &bytes.ok_or(Error::Corrupt)?, digest(hash)?)?;
    if doc.revision != positive(revision)? {
        return Err(Error::Corrupt);
    }
    let settings = doc.restore_disabled()?;
    Ok(Some((doc, settings)))
}
