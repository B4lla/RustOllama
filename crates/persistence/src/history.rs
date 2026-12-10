//! Offline fixture history. UID must come from the trusted local caller, not a model
//! or wire request. No provider, IPC, or secret storage is authorized here.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, MessageId, OwnerId, SessionId};

pub const MAX_MESSAGE_BYTES: usize = 65_536;
const MAX_PAGE: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageRole { User, Assistant }
impl MessageRole {
    pub fn as_str(self) -> &'static str {
        match self { Self::User => "user", Self::Assistant => "assistant" }
    }
    pub fn parse(value: &str) -> Result<Self> {
        match value { "user" => Ok(Self::User), "assistant" => Ok(Self::Assistant), _ => Err(StoreError::InvalidHistory) }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct ConversationSummary { pub id: ConversationId, pub created_ms: u64 }
// No Debug derive: avoid accidental transcript output in diagnostic logs.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    pub sequence: u64,
    pub id: MessageId,
    pub role: MessageRole,
    pub body: String,
    pub created_ms: u64,
}
/// Trusted caller supplies already reviewed local text. No Debug: text is
/// sensitive. The database enforces exact owner/chat/session and tail CAS.
pub struct ImportMessage {
    pub id: MessageId,
    pub role: MessageRole,
    pub body: String,
    pub created_ms: u64,
}
const MAX_IMPORT: usize = 1024;
const MAX_IMPORT_BYTES: usize = 4 * 1024 * 1024;
fn integer(value: u64) -> Result<i64> { i64::try_from(value).map_err(|_| StoreError::IntegerRange) }
fn unsigned(value: i64) -> Result<u64> { u64::try_from(value).map_err(|_| StoreError::Integrity) }
fn page(limit: u32) -> Result<i64> {
    if limit == 0 || limit > MAX_PAGE { return Err(StoreError::InvalidHistory); }
    Ok(i64::from(limit))
}
impl Instance {
    pub async fn create_conversation(&mut self, uid: u32, id: &ConversationId, now: u64) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/create_conversation.sql"))
            .bind(i64::from(uid)).bind(id.as_str()).bind(integer(now)?).execute(&self.pool).await?.rows_affected();
        if rows != 1 { return Err(StoreError::HistoryUnavailable); }
        Ok(())
    }
    pub async fn append_message(&mut self, uid: u32, chat: &ConversationId, id: &MessageId, role: MessageRole, body: &str, now: u64) -> Result<u64> {
        if body.is_empty() || body.len() > MAX_MESSAGE_BYTES { return Err(StoreError::InvalidHistory); }
        let seq: Option<i64> = sqlx::query_scalar(include_str!("../queries/append_conversation_message.sql"))
            .bind(i64::from(uid)).bind(chat.as_str()).bind(id.as_str()).bind(role.as_str()).bind(body).bind(integer(now)?)
            .fetch_optional(&self.pool).await?;
        unsigned(seq.ok_or(StoreError::HistoryUnavailable)?)
    }
    /// One local atomic append to an existing open logical session.
    /// No implicit creation, deduplication, cross-owner merge or replay.
    /// A duplicate, wrong tail or failed insert rolls back every message.
    pub async fn import_reviewed_messages(&mut self, uid: u32, owner: &OwnerId,
        chat: &ConversationId, session: &SessionId, expected_tail: u64, messages: &[ImportMessage],
    ) -> Result<u64> {
        if messages.is_empty() || messages.len() > MAX_IMPORT { return Err(StoreError::InvalidHistory); }
        let mut bytes = 0usize;
        let mut unique = std::collections::HashSet::new();
        for m in messages {
            bytes = bytes.checked_add(m.body.len()).ok_or(StoreError::InvalidHistory)?;
            if m.body.is_empty() || m.body.len() > MAX_MESSAGE_BYTES || m.body.contains('\0')
                || !unique.insert(m.id.as_str()) || bytes > MAX_IMPORT_BYTES { return Err(StoreError::InvalidHistory); }
            integer(m.created_ms)?;
        }
        let mut tx = self.pool.begin().await?;
        // Obtain the existing session and history tail under the same SQL
        // transaction; a concurrent SQLite writer causes a failure rather
        // than appending to an unchecked tail.
        let tail: Option<i64> = sqlx::query_scalar(
            "SELECT coalesce((SELECT max(m.seq) FROM conversation_message m
             WHERE m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id),0)
             FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id
             JOIN conversation_session s ON s.owner_id=c.owner_id AND s.conversation_id=c.conversation_id
             WHERE l.singleton=1 AND l.linux_uid=?1 AND l.owner_id=?2
             AND c.conversation_id=?3 AND s.session_id=?4 AND c.deleted_ms IS NULL AND s.closed_ms IS NULL")
            .bind(i64::from(uid)).bind(owner.as_str()).bind(chat.as_str()).bind(session.as_str())
            .fetch_optional(&mut *tx).await?;
        if tail != Some(integer(expected_tail)?) { return Err(StoreError::HistoryUnavailable); }
        let mut next = expected_tail;
        for m in messages {
            let seq: Option<i64> = sqlx::query_scalar(include_str!("../queries/append_conversation_message.sql"))
                .bind(i64::from(uid)).bind(chat.as_str()).bind(m.id.as_str()).bind(m.role.as_str())
                .bind(&m.body).bind(integer(m.created_ms)?).fetch_optional(&mut *tx).await?;
            next = next.checked_add(1).ok_or(StoreError::IntegerRange)?;
            if seq != Some(integer(next)?) { return Err(StoreError::HistoryUnavailable); }
        }
        tx.commit().await?;
        Ok(next)
    }
    pub async fn list_conversations(&self, uid: u32, after: Option<&ConversationId>, limit: u32) -> Result<Vec<ConversationSummary>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(include_str!("../queries/list_conversations.sql"))
            .bind(i64::from(uid)).bind(after.map_or("", ConversationId::as_str)).bind(page(limit)?).fetch_all(&self.pool).await?;
        rows.into_iter().map(|(id, created)| Ok(ConversationSummary {
            id: ConversationId::parse(&id).map_err(|_| StoreError::Integrity)?, created_ms: unsigned(created)?,
        })).collect()
    }
    pub async fn read_messages(&self, uid: u32, chat: &ConversationId, after: u64, limit: u32) -> Result<Vec<HistoryMessage>> {
        let rows: Vec<(i64, String, String, String, i64)> = sqlx::query_as(include_str!("../queries/read_conversation_messages.sql"))
            .bind(i64::from(uid)).bind(chat.as_str()).bind(integer(after)?).bind(page(limit)?).fetch_all(&self.pool).await?;
        rows.into_iter().map(|(seq, id, role, body, created)| Ok(HistoryMessage {
            sequence: unsigned(seq)?, id: MessageId::parse(&id).map_err(|_| StoreError::Integrity)?,
            role: MessageRole::parse(&role)?, body, created_ms: unsigned(created)?,
        })).collect()
    }
    /// Explicit whole-chat logical deletion. Tombstone and message removal are one statement.
    /// Not physical erasure, nor a cross-backup tombstone registry.
    pub async fn delete_conversation(&mut self, uid: u32, id: &ConversationId, now: u64) -> Result<()> {
        let rows = sqlx::query(include_str!("../queries/delete_conversation_v7.sql"))
            .bind(i64::from(uid)).bind(id.as_str()).bind(integer(now)?).execute(&self.pool).await?.rows_affected();
        if rows != 1 { return Err(StoreError::HistoryUnavailable); }
        Ok(())
    }
}
