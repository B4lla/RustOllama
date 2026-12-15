//! Offline recovery of saved provider bindings. Never reconnects or grants access.
use crate::cas_metadata::valid_id;
use crate::scheduled_jobs::{int, uint};
use crate::{Instance, ProviderAccountKey, ProviderBinding, ProviderKind, Result, StoreError, UsagePage};
use crate::provider_metadata::list_provider_usage_on;
use ai_domain::{RunId, SessionId};
use sqlx::SqliteConnection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSessionState {
    Saved,
    SessionClosed,
    AccountRevoked,
    CapabilityExpired,
    CapabilityChanged,
    NotYetObserved,
    Unavailable,
}

impl ProviderSessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::SessionClosed => "session_closed",
            Self::AccountRevoked => "account_revoked",
            Self::CapabilityExpired => "capability_expired",
            Self::CapabilityChanged => "capability_changed",
            Self::NotYetObserved => "not_yet_observed",
            Self::Unavailable => "unavailable",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "saved" => Ok(Self::Saved),
            "session_closed" => Ok(Self::SessionClosed),
            "account_revoked" => Ok(Self::AccountRevoked),
            "capability_expired" => Ok(Self::CapabilityExpired),
            "capability_changed" => Ok(Self::CapabilityChanged),
            "not_yet_observed" => Ok(Self::NotYetObserved),
            "unavailable" => Ok(Self::Unavailable),
            _ => Err(StoreError::Integrity),
        }
    }
}

/// A point-in-time local observation, not permission to reconnect or send a turn.
/// No Debug implementation: the binding contains an opaque provider reference.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedProviderSession {
    pub session: SessionId,
    pub provider: ProviderKind,
    pub state: ProviderSessionState,
    pub binding: ProviderBinding,
}

pub struct SavedProviderSessionPage {
    pub records: Vec<SavedProviderSession>,
    pub next: Option<SessionId>,
}

/// Historical turn reference with the current local state of its immutable session.
/// The nested binding describes the session at creation. The separate turn
/// revision is known only for bindings recorded at schema v45 or later.
/// No Debug implementation and no authority to resume or send a request.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedProviderTurn {
    pub run: RunId,
    pub session: SavedProviderSession,
    pub turn_ref: String,
    pub created_ms: u64,
    /// None means legacy history, never an inferred revision.
    pub capability_revision: Option<u64>,
}

type SnapshotRow = (String, String, i64, i64, String, i64, String, String);
const GET: &str = concat!(
    include_str!("../queries/provider_session_snapshot.sql"),
    " AND b.session_id=?3;",
);
const PAGE: &str = concat!(
    include_str!("../queries/provider_session_snapshot.sql"),
    " AND b.session_id>?3 ORDER BY b.session_id LIMIT ?4;",
);

const ACCOUNT_PAGE: &str = concat!(
    include_str!("../queries/provider_session_snapshot.sql"),
    " AND b.session_id>?3 AND b.account_id=?5 AND b.epoch=?6 AND a.provider=?7 ORDER BY b.session_id LIMIT ?4;",
);

fn decode(row: SnapshotRow) -> Result<SavedProviderSession> {
    let (session, account, epoch, capability, thread, created, provider, state) = row;
    if !valid_id(&account) || !valid_id(&thread) || epoch <= 0 || capability <= 0 {
        return Err(StoreError::Integrity);
    }
    Ok(SavedProviderSession {
        session: SessionId::parse(&session).map_err(|_| StoreError::Integrity)?,
        provider: ProviderKind::parse(&provider)?,
        state: ProviderSessionState::parse(&state)?,
        binding: ProviderBinding {
            account: ProviderAccountKey {
                id: account,
                epoch: uint(epoch)?,
            },
            capability_revision: uint(capability)?,
            thread_ref: thread,
            created_ms: uint(created)?,
        },
    })
}

pub(super) async fn inspect_on(
    conn: &mut SqliteConnection,
    uid: u32,
    session: &SessionId,
    now: u64,
) -> Result<Option<SavedProviderSession>> {
    sqlx::query_as(GET)
        .bind(i64::from(uid))
        .bind(int(now)?)
        .bind(session.as_str())
        .fetch_optional(conn)
        .await?
        .map(decode)
        .transpose()
}

impl Instance {
    pub async fn inspect_provider_session(
        &self,
        uid: u32,
        session: &SessionId,
        now: u64,
    ) -> Result<Option<SavedProviderSession>> {
        let mut conn = self.pool.acquire().await?;
        inspect_on(&mut conn, uid, session, now).await
    }

    /// Recover a turn and its account/session in one read transaction.
    /// The current session state is evaluated at now, even for historical turns.
    pub async fn inspect_provider_turn(
        &self,
        uid: u32,
        run: &RunId,
        now: u64,
    ) -> Result<Option<SavedProviderTurn>> {
        let mut tx = self.pool.begin().await?;
        let result = inspect_turn_on(&mut tx, uid, run, now).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// The binding and receipt page are read from one SQLite snapshot.
    /// No remote request, resume or authentication of provider evidence.
    pub async fn inspect_provider_run_usage(
        &self, uid: u32, run: &RunId, now: u64, after: u64, limit: u32,
    ) -> Result<Option<(SavedProviderTurn, UsagePage)>> {
        if !(1..=64).contains(&limit) { return Err(StoreError::ProviderTransition); }
        let _ = int(after)?;
        let mut tx = self.pool.begin().await?;
        let result = if let Some(turn) = inspect_turn_on(&mut tx, uid, run, now).await? {
            let page = list_provider_usage_on(&mut tx, uid, &turn.session.session, run, after, limit).await?;
            Some((turn, page))
        } else {
            None
        };
        tx.commit().await?;
        Ok(result)
    }

    /// Keyset page, including closed or revoked bindings as historical records.
    pub async fn list_saved_provider_sessions(
        &self,
        uid: u32,
        after: Option<&SessionId>,
        limit: u32,
        now: u64,
    ) -> Result<SavedProviderSessionPage> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidCatalogPage);
        }
        let rows: Vec<SnapshotRow> = sqlx::query_as(PAGE)
            .bind(i64::from(uid))
            .bind(int(now)?)
            .bind(after.map_or("", SessionId::as_str))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        session_page(rows, limit)
    }

    /// Historical sessions for exactly one provider/account epoch, never another
    /// account or a replacement login. Suitable for account-scoped recovery UI.
    pub async fn list_provider_account_sessions(
        &self,
        uid: u32,
        provider: ProviderKind,
        account: &ProviderAccountKey,
        after: Option<&SessionId>,
        limit: u32,
        now: u64,
    ) -> Result<SavedProviderSessionPage> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidCatalogPage);
        }
        if !valid_id(&account.id) || account.epoch == 0 {
            return Err(StoreError::ProviderTransition);
        }
        let rows: Vec<SnapshotRow> = sqlx::query_as(ACCOUNT_PAGE)
            .bind(i64::from(uid))
            .bind(int(now)?)
            .bind(after.map_or("", SessionId::as_str))
            .bind(i64::from(limit) + 1)
            .bind(&account.id)
            .bind(int(account.epoch)?)
            .bind(provider.as_str())
            .fetch_all(&self.pool)
            .await?;
        session_page(rows, limit)
    }
}

fn session_page(rows: Vec<SnapshotRow>, limit: u32) -> Result<SavedProviderSessionPage> {
    let mut records = rows.into_iter().map(decode).collect::<Result<Vec<_>>>()?;
    let next = if records.len() > limit as usize {
        records.pop();
        records.last().map(|record| record.session.clone())
    } else {
        None
    };
    Ok(SavedProviderSessionPage { records, next })
}

async fn inspect_turn_on(conn: &mut SqliteConnection, uid: u32, run: &RunId, now: u64) -> Result<Option<SavedProviderTurn>> {
        let row: Option<(String, String, i64, Option<i64>)> = sqlx::query_as(
            "SELECT t.session_id,t.turn_ref,t.created_ms,t.capability_revision FROM local_owner l
             JOIN provider_turn_binding t USING(owner_id)
             JOIN run_session r ON r.owner_id=t.owner_id AND r.run_id=t.run_id
                 AND r.session_id=t.session_id
             WHERE l.singleton=1 AND l.linux_uid=?1 AND t.run_id=?2",
        )
        .bind(i64::from(uid))
        .bind(run.as_str())
        .fetch_optional(&mut *conn)
        .await?;
        let result = if let Some((id, turn_ref, created, capability)) = row {
            let session_id = SessionId::parse(&id).map_err(|_| StoreError::Integrity)?;
            let session = inspect_on(&mut *conn, uid, &session_id, now)
                .await?
                .ok_or(StoreError::Integrity)?;
            let created_ms = uint(created)?;
            if !valid_id(&turn_ref) || created_ms < session.binding.created_ms || capability.is_some_and(|r| r <= 0) {
                return Err(StoreError::Integrity);
            }
            Some(SavedProviderTurn {
                run: run.clone(),
                session,
                turn_ref,
                created_ms,
                capability_revision: capability.map(uint).transpose()?,
            })
        } else {
            None
        };
        Ok(result)
}

