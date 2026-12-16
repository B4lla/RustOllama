//! Offline recovery of saved provider bindings. Never reconnects or grants access.
use crate::cas_metadata::valid_id;
use crate::scheduled_jobs::{int, uint};
use crate::{Instance, ProviderAccountKey, ProviderBinding, ProviderKind, Result, StoreError};
use ai_domain::SessionId;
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

type SnapshotRow = (String, String, i64, i64, String, i64, String, String);
const GET: &str = concat!(
    include_str!("../queries/provider_session_snapshot.sql"),
    " AND b.session_id=?3;",
);
const PAGE: &str = concat!(
    include_str!("../queries/provider_session_snapshot.sql"),
    " AND b.session_id>?3 ORDER BY b.session_id LIMIT ?4;",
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
        let mut records = rows.into_iter().map(decode).collect::<Result<Vec<_>>>()?;
        let next = if records.len() > limit as usize {
            records.pop();
            records.last().map(|record| record.session.clone())
        } else {
            None
        };
        Ok(SavedProviderSessionPage { records, next })
    }
}
