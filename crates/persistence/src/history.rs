//! Offline fixture history. UID must come from the trusted local caller, not a model
//! or wire request. No provider, IPC, or secret storage is authorized here.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, MessageId};

pub const MAX_MESSAGE_BYTES: usize = 65_536;
const MAX_PAGE: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageRole {
    User,
    Assistant,
}
impl MessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            _ => Err(StoreError::InvalidHistory),
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationSummary {
    pub id: ConversationId,
    pub created_ms: u64,
}
// No Debug derive: avoid accidental transcript output in diagnostic logs.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    pub sequence: u64,
    pub id: MessageId,
    pub role: MessageRole,
    pub body: String,
    pub created_ms: u64,
}
fn integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StoreError::IntegerRange)
}
fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| StoreError::Integrity)
}
fn page(limit: u32) -> Result<i64> {
    if limit == 0 || limit > MAX_PAGE {
        return Err(StoreError::InvalidHistory);
    }
    Ok(i64::from(limit))
}
impl Instance {
    pub async fn create_conversation(
        &mut self,
        uid: u32,
        id: &ConversationId,
        now: u64,
    ) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/create_conversation.sql"))
            .bind(i64::from(uid))
            .bind(id.as_str())
            .bind(integer(now)?)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if rows != 1 {
            return Err(StoreError::HistoryUnavailable);
        }
        Ok(())
    }
    pub async fn append_message(
        &mut self,
        uid: u32,
        chat: &ConversationId,
        id: &MessageId,
        role: MessageRole,
        body: &str,
        now: u64,
    ) -> Result<u64> {
        if body.is_empty() || body.len() > MAX_MESSAGE_BYTES {
            return Err(StoreError::InvalidHistory);
        }
        let seq: Option<i64> =
            sqlx::query_scalar(include_str!("../queries/append_conversation_message.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .bind(id.as_str())
                .bind(role.as_str())
                .bind(body)
                .bind(integer(now)?)
                .fetch_optional(&self.pool)
                .await?;
        unsigned(seq.ok_or(StoreError::HistoryUnavailable)?)
    }
    pub async fn list_conversations(
        &self,
        uid: u32,
        after: Option<&ConversationId>,
        limit: u32,
    ) -> Result<Vec<ConversationSummary>> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as(include_str!("../queries/list_conversations.sql"))
                .bind(i64::from(uid))
                .bind(after.map_or("", ConversationId::as_str))
                .bind(page(limit)?)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, created)| {
                Ok(ConversationSummary {
                    id: ConversationId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    created_ms: unsigned(created)?,
                })
            })
            .collect()
    }
    pub async fn read_messages(
        &self,
        uid: u32,
        chat: &ConversationId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<HistoryMessage>> {
        let rows: Vec<(i64, String, String, String, i64)> =
            sqlx::query_as(include_str!("../queries/read_conversation_messages.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .bind(integer(after)?)
                .bind(page(limit)?)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(seq, id, role, body, created)| {
                Ok(HistoryMessage {
                    sequence: unsigned(seq)?,
                    id: MessageId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    role: MessageRole::parse(&role)?,
                    body,
                    created_ms: unsigned(created)?,
                })
            })
            .collect()
    }
    /// Return only the explicitly selected sequence. An absent, deleted,
    /// foreign or oversized message is unavailable; never read its neighbors.
    pub async fn read_selected_message(
        &self,
        uid: u32,
        chat: &ConversationId,
        seq: u64,
        max_bytes: usize,
    ) -> Result<HistoryMessage> {
        if seq == 0 || !(1..=MAX_MESSAGE_BYTES).contains(&max_bytes) {
            return Err(StoreError::InvalidHistory);
        }
        let row: Option<(i64, String, String, String, i64)> =
            sqlx::query_as(include_str!("../queries/read_selected_message.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .bind(integer(seq)?)
                .bind(i64::try_from(max_bytes).map_err(|_| StoreError::IntegerRange)?)
                .fetch_optional(&self.pool)
                .await?;
        let (seq, id, role, body, created) = row.ok_or(StoreError::HistoryUnavailable)?;
        Ok(HistoryMessage {
            sequence: unsigned(seq)?,
            id: MessageId::parse(&id).map_err(|_| StoreError::Integrity)?,
            role: MessageRole::parse(&role)?,
            body,
            created_ms: unsigned(created)?,
        })
    }

    /// Explicit whole-chat logical deletion. Tombstone and message removal are one statement.
    /// Not physical erasure, nor a cross-backup tombstone registry.
    pub async fn delete_conversation(
        &mut self,
        uid: u32,
        id: &ConversationId,
        now: u64,
    ) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/delete_conversation_v7.sql"))
            .bind(i64::from(uid))
            .bind(id.as_str())
            .bind(integer(now)?)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if rows != 1 {
            return Err(StoreError::HistoryUnavailable);
        }
        Ok(())
    }
}
