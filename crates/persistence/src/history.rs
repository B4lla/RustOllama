//! Offline fixture history. UID must come from the trusted local caller, not a model
//! or wire request. No provider, IPC, or secret storage is authorized here.
use crate::{Instance, ProjectRef, ProviderPrincipal, Result, StoreError};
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
/// Immutable snapshot of the exact prior conversation message prefix.
/// No Debug or serialization: fingerprints are private local metadata.
pub struct ProviderTranscript {
    pub tail:u64,
    pub fingerprints:Vec<[u8;32]>,
}
/// Same canonical role/length/content digest as the Codex history pager.
pub(crate) fn transcript_fingerprint(role:MessageRole,body:&str)->Result<[u8;32]>{
    use sha2::{Digest,Sha256};
    if body.is_empty()||body.len()>MAX_MESSAGE_BYTES||body.contains('\0'){return Err(StoreError::InvalidHistory);}
    let mut h=Sha256::new();
    h.update(b"rust-ai/codex-local-transcript-message/v1");
    h.update([u8::from(role==MessageRole::Assistant)]);
    h.update((body.len() as u64).to_le_bytes());h.update(body.as_bytes());
    Ok(h.finalize().into())
}
/// Read under one transaction, bounded by count and byte budget. The
/// append transaction rechecks this same prefix, not merely its length.
pub(crate) async fn provider_transcript_in(tx:&mut sqlx::SqliteConnection,owner:&str,chat:&str)->Result<ProviderTranscript>{
    let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation WHERE owner_id=?1 AND conversation_id=?2 AND deleted_ms IS NULL)")
        .bind(owner).bind(chat).fetch_one(&mut *tx).await?;
    if live!=1{return Err(StoreError::HistoryUnavailable);}
    let (count,bytes):(i64,i64)=sqlx::query_as("SELECT count(*),coalesce(sum(length(CAST(body AS BLOB))),0) FROM conversation_message WHERE owner_id=?1 AND conversation_id=?2")
        .bind(owner).bind(chat).fetch_one(&mut *tx).await?;
    if !(0..=1024).contains(&count)||!(0..=4*1024*1024).contains(&bytes){return Err(StoreError::InvalidHistory);}
    let rows:Vec<(i64,String,String)>=sqlx::query_as("SELECT seq,role,body FROM conversation_message WHERE owner_id=?1 AND conversation_id=?2 ORDER BY seq LIMIT 1025")
        .bind(owner).bind(chat).fetch_all(&mut *tx).await?;
    if rows.len()!=count as usize{return Err(StoreError::Integrity);}
    let mut tail=0u64;let mut fingerprints=Vec::with_capacity(rows.len());
    for (seq,role,body) in rows{
        let seq=unsigned(seq)?;
        if tail.checked_add(1)!=Some(seq){return Err(StoreError::Integrity);}
        fingerprints.push(transcript_fingerprint(MessageRole::parse(&role)?,&body)?);
        tail=seq;
    }
    Ok(ProviderTranscript{tail,fingerprints})
}
impl Instance{
    pub async fn provider_transcript(&self,principal:ProviderPrincipal<'_>,owner:&OwnerId,
        chat:&ConversationId)->Result<ProviderTranscript>{
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Err(StoreError::OwnerBinding);}
        let value=provider_transcript_in(&mut *tx,owner.as_str(),chat.as_str()).await?;
        tx.commit().await?;Ok(value)
    }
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

impl Instance {
    /// Atomic creation of a new provider chat and session for a verified
    /// principal. Optional project must already be live in the same workspace.
    /// No implicit project creation or resurrection.
    pub async fn create_provider_chat(&mut self, principal:ProviderPrincipal<'_>, owner:&OwnerId,
        chat:&ConversationId, session:&SessionId, project:Option<&ProjectRef>, now:u64)->Result<()>{
        let now=integer(now)?;
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await? {return Err(StoreError::OwnerBinding);}
        let inserted=sqlx::query("INSERT INTO conversation(owner_id,conversation_id,created_ms)
            VALUES(?1,?2,?3) ON CONFLICT(owner_id,conversation_id) DO NOTHING")
            .bind(owner.as_str()).bind(chat.as_str()).bind(now).execute(&mut *tx).await?.rows_affected();
        if inserted!=1{return Err(StoreError::HistoryUnavailable);}
        if let Some(p)=project{
            let linked=sqlx::query("INSERT INTO conversation_project(owner_id,conversation_id,project_id)
                SELECT p.owner_id,?2,p.project_id FROM owner_project p
                JOIN owner_workspace w USING(owner_id,workspace_id)
                WHERE p.owner_id=?1 AND p.project_id=?3 AND p.workspace_id=?4 AND p.retired=0 AND w.retired=0")
                .bind(owner.as_str()).bind(chat.as_str()).bind(p.project.as_str()).bind(p.workspace.as_str())
                .execute(&mut *tx).await?.rows_affected();
            if linked!=1{return Err(StoreError::CatalogUnavailable);}
        }
        let created=sqlx::query("INSERT INTO conversation_session(owner_id,session_id,conversation_id,created_ms)
            VALUES(?1,?2,?3,?4) ON CONFLICT(owner_id,session_id) DO NOTHING")
            .bind(owner.as_str()).bind(session.as_str()).bind(chat.as_str()).bind(now)
            .execute(&mut *tx).await?.rows_affected();
        if created!=1{return Err(StoreError::SessionUnavailable);}
        tx.commit().await?;
        Ok(())
    }
    pub async fn read_provider_messages(&self, principal:ProviderPrincipal<'_>,owner:&OwnerId,
        chat:&ConversationId,after:u64,limit:u32)->Result<Vec<HistoryMessage>>{
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Err(StoreError::OwnerBinding);}
        let rows:Vec<(i64,String,String,String,i64)>=sqlx::query_as(
            "SELECT m.seq,m.message_id,m.role,m.body,m.created_ms FROM conversation_message m
             JOIN conversation c USING(owner_id,conversation_id)
             WHERE m.owner_id=?1 AND m.conversation_id=?2 AND m.seq>?3 AND c.deleted_ms IS NULL
             ORDER BY m.seq LIMIT ?4")
            .bind(owner.as_str()).bind(chat.as_str()).bind(integer(after)?).bind(page(limit)?)
            .fetch_all(&mut *tx).await?;
        tx.commit().await?;
        rows.into_iter().map(|(seq,id,role,body,created)|Ok(HistoryMessage{
            sequence:unsigned(seq)?,id:MessageId::parse(&id).map_err(|_|StoreError::Integrity)?,
            role:MessageRole::parse(&role)?,body,created_ms:unsigned(created)?,
        })).collect()
    }
    pub async fn list_provider_chats(&self,principal:ProviderPrincipal<'_>,owner:&OwnerId,
        after:Option<&ConversationId>,limit:u32)->Result<Vec<ConversationSummary>>{
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Err(StoreError::OwnerBinding);}
        let rows:Vec<(String,i64)>=sqlx::query_as("SELECT conversation_id,created_ms FROM conversation
            WHERE owner_id=?1 AND conversation_id>?2 AND deleted_ms IS NULL ORDER BY conversation_id LIMIT ?3")
            .bind(owner.as_str()).bind(after.map_or("",ConversationId::as_str)).bind(page(limit)?)
            .fetch_all(&mut *tx).await?;
        tx.commit().await?;
        rows.into_iter().map(|(id,created)|Ok(ConversationSummary{id:ConversationId::parse(&id)
            .map_err(|_|StoreError::Integrity)?,created_ms:unsigned(created)?})).collect()
    }
}
