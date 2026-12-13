//! Offline fixture history. UID must come from the trusted local caller, not a model
//! or wire request. No provider, IPC, or secret storage is authorized here.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, MessageId};

pub const MAX_MESSAGE_BYTES: usize = 65_536;
pub const MAX_CONVERSATION_TITLE_BYTES: usize = 256;
fn valid_title(title: &str) -> bool {
    !title.is_empty() && title.len() <= MAX_CONVERSATION_TITLE_BYTES
        && title.trim() == title && !title.chars().any(char::is_control)
}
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
    pub title: Option<String>,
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
async fn persist_title(conn: &mut sqlx::SqliteConnection, uid: u32, chat: &ConversationId, title: &str) -> Result<()> {
    let rows = sqlx::query(include_str!("../queries/rename_conversation.sql"))
        .bind(i64::from(uid)).bind(chat.as_str()).bind(title)
        .execute(conn).await?.rows_affected();
    if rows == 1 { Ok(()) } else { Err(StoreError::HistoryUnavailable) }
}
fn page(limit: u32) -> Result<i64> {
    if limit == 0 || limit > MAX_PAGE {
        return Err(StoreError::InvalidHistory);
    }
    Ok(i64::from(limit))
}
#[derive(Clone,PartialEq,Eq)]
pub enum ChatDescription{Absent,Live{title:Option<String>,last_sequence:u64},Deleted}
impl Instance {
    /// Exact state including tombstone, without listing other chats or returning body text.
    pub async fn describe_conversation(&self,uid:u32,chat:&ConversationId)->Result<ChatDescription>{
        let row:Option<(Option<String>,Option<i64>,Option<String>,i64)>=sqlx::query_as(
            "SELECT c.conversation_id,c.deleted_ms,t.title,coalesce((SELECT max(m.seq) FROM conversation_message m WHERE m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id),0) FROM local_owner l LEFT JOIN conversation c ON c.owner_id=l.owner_id AND c.conversation_id=?2 LEFT JOIN conversation_title t ON t.owner_id=c.owner_id AND t.conversation_id=c.conversation_id WHERE l.singleton=1 AND l.linux_uid=?1")
            .bind(i64::from(uid)).bind(chat.as_str()).fetch_optional(&self.pool).await?;
        let (id,deleted,title,last)=row.ok_or(StoreError::HistoryUnavailable)?;
        if id.is_none(){return Ok(ChatDescription::Absent);}
        if deleted.is_some(){return Ok(ChatDescription::Deleted);}
        if title.as_deref().is_some_and(|t|!valid_title(t)){return Err(StoreError::Integrity);}
        Ok(ChatDescription::Live{title,last_sequence:unsigned(last)?})
    }
    /// Explicit local owner and live conversation fence, including empty chats.
    pub async fn history_available(&self,uid:u32,chat:&ConversationId)->Result<bool>{
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=? AND c.conversation_id=? AND c.deleted_ms IS NULL)")
            .bind(i64::from(uid)).bind(chat.as_str()).fetch_one(&self.pool).await?;
        Ok(n==1)
    }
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
    /// Create a conversation and initial title in one transaction.
    pub async fn create_named_conversation(&mut self, uid: u32, chat: &ConversationId, title: &str, now: u64) -> Result<()> {
        if !valid_title(title) { return Err(StoreError::InvalidConversationTitle); }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(include_str!("../queries/create_conversation.sql"))
            .bind(i64::from(uid)).bind(chat.as_str()).bind(integer(now)?)
            .execute(&mut *tx).await?.rows_affected();
        if rows != 1 { return Err(StoreError::HistoryUnavailable); }
        persist_title(&mut tx, uid, chat, title).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn rename_conversation(&mut self, uid: u32, chat: &ConversationId, title: &str) -> Result<()> {
        if !valid_title(title) { return Err(StoreError::InvalidConversationTitle); }
        let mut conn = self.pool.acquire().await?;
        persist_title(&mut conn, uid, chat, title).await
    }
    /// Exact retries return the original sequence; changed payloads are refused.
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
        let mut tx = self.pool.begin().await?;
        let appended: Option<i64> =
            sqlx::query_scalar(include_str!("../queries/append_conversation_message.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .bind(id.as_str())
                .bind(role.as_str())
                .bind(body)
                .bind(integer(now)?)
                .fetch_optional(&mut *tx)
                .await?;
        let seq = match appended {
            Some(seq) => seq,
            None => sqlx::query_scalar(include_str!("../queries/replay_message_receipt.sql"))
                .bind(i64::from(uid)).bind(chat.as_str()).bind(id.as_str()).bind(role.as_str()).bind(body)
                .fetch_optional(&mut *tx).await?.ok_or(StoreError::HistoryUnavailable)?,
        };
        let seq = unsigned(seq)?;
        tx.commit().await?;
        Ok(seq)
    }
    pub async fn list_conversations(
        &self,
        uid: u32,
        after: Option<&ConversationId>,
        limit: u32,
    ) -> Result<Vec<ConversationSummary>> {
        let rows: Vec<(String, i64, Option<String>)> =
            sqlx::query_as(include_str!("../queries/list_named_conversations.sql"))
                .bind(i64::from(uid))
                .bind(after.map_or("", ConversationId::as_str))
                .bind(page(limit)?)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, created, title)| {
                if title.as_deref().is_some_and(|text| !valid_title(text)) { return Err(StoreError::Integrity); }
                Ok(ConversationSummary {
                    id: ConversationId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    created_ms: unsigned(created)?,
                    title,
                })
            })
            .collect()
    }
    /// A named, bounded page restricted to one active project of this owner.
    /// No conversation binding, path access or runtime permission is granted.
    pub async fn list_project_conversations(&self,uid:u32,project:&ai_domain::ProjectId,
        after:Option<&ConversationId>,limit:u32)->Result<Vec<ConversationSummary>>{
        let limit=page(limit)?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_project p USING(owner_id)
            JOIN owner_workspace w USING(owner_id,workspace_id) WHERE l.singleton=1 AND l.linux_uid=? AND p.project_id=? AND p.retired=0 AND w.retired=0)")
            .bind(i64::from(uid)).bind(project.as_str()).fetch_one(&self.pool).await?;
        if exists!=1{return Err(StoreError::CatalogUnavailable);}
        let rows:Vec<(String,i64,Option<String>)>=sqlx::query_as(include_str!("../queries/list_project_conversations.sql"))
            .bind(i64::from(uid)).bind(project.as_str()).bind(after.map_or("",ConversationId::as_str)).bind(limit)
            .fetch_all(&self.pool).await?;
        rows.into_iter().map(|(id,created,title)|{
            if title.as_deref().is_some_and(|t|!valid_title(t)){return Err(StoreError::Integrity);}
            Ok(ConversationSummary{id:ConversationId::parse(&id).map_err(|_|StoreError::Integrity)?,created_ms:unsigned(created)?,title})
        }).collect()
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
