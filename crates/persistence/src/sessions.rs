//! Offline logical session references. An open record is not a process lease.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, SessionId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: SessionId,
    pub conversation: ConversationId,
    pub created_ms: u64,
    pub closed_ms: Option<u64>,
}
fn integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StoreError::IntegerRange)
}
fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| StoreError::Integrity)
}
impl Instance {
    pub async fn create_session(
        &mut self,
        uid: u32,
        id: &SessionId,
        chat: &ConversationId,
        now: u64,
    ) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/create_session.sql"))
            .bind(i64::from(uid))
            .bind(id.as_str())
            .bind(chat.as_str())
            .bind(integer(now)?)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if rows != 1 {
            return Err(StoreError::SessionUnavailable);
        }
        Ok(())
    }
    pub async fn close_session(&mut self, uid: u32, id: &SessionId, now: u64) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/close_session.sql"))
            .bind(i64::from(uid))
            .bind(id.as_str())
            .bind(integer(now)?)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if rows != 1 {
            return Err(StoreError::SessionUnavailable);
        }
        Ok(())
    }
    pub async fn list_sessions(
        &self,
        uid: u32,
        after: Option<&SessionId>,
        limit: u32,
    ) -> Result<Vec<SessionSummary>> {
        if !(1..=16).contains(&limit) {
            return Err(StoreError::InvalidSessionPage);
        }
        let rows: Vec<(String, String, i64, Option<i64>)> =
            sqlx::query_as(include_str!("../queries/list_sessions.sql"))
                .bind(i64::from(uid))
                .bind(after.map_or("", SessionId::as_str))
                .bind(i64::from(limit))
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, chat, created, closed)| {
                Ok(SessionSummary {
                    id: SessionId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    conversation: ConversationId::parse(&chat)
                        .map_err(|_| StoreError::Integrity)?,
                    created_ms: unsigned(created)?,
                    closed_ms: closed.map(unsigned).transpose()?,
                })
            })
            .collect()
    }
}
