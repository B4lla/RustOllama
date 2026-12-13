//! Offline fixture history. UID must come from the trusted local caller, not a model
//! or wire request. No provider, IPC, or secret storage is authorized here.
use crate::{Instance, Result, StoreError};
use crate::{ProviderAccountKey, ProviderKind, ProviderSessionState};
use ai_domain::{
    ConversationId, CorrelationId, MessageId, Origin, OwnerId, RunEvent, RunEventInput, RunId,
    RunState, SessionId, Version,
};
use std::collections::BTreeSet;

/// Metadata of an independently verified native terminal. No provider
/// authority is granted here. Native interruption maps to Cancelled;
/// Interrupted remains exclusively the startup recovery classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderTerminalDraft {
    pub expected_sequence: u64,
    pub state: RunState,
    pub native_observed_ms: u64,
    pub expires_ms: u64,
}
/// The local maintenance run is not a chat turn. A reviewed completed
/// checkpoint is required by the daemon; storage checks only metadata.
pub struct ProviderMaintenance<'a> {
    pub session: &'a SessionId,
    pub account: &'a ProviderAccountKey,
    pub capability_revision: u64,
    pub native: &'a str,
    pub previous: &'a RunId,
    pub run: &'a RunId,
    pub expected_sequence: u64,
}
/// Durable observation, not a credential or permission to resume a worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderCompactionOutcome {
    Completed,
    CompletedUnmeasured,
    NoReduction,
}
impl ProviderCompactionOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::CompletedUnmeasured => "completed_unmeasured",
            Self::NoReduction => "no_reduction",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "completed" => Ok(Self::Completed),
            "completed_unmeasured" => Ok(Self::CompletedUnmeasured),
            "no_reduction" => Ok(Self::NoReduction),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCompactionReceipt {
    pub outcome: ProviderCompactionOutcome,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub checkpoint_before: [u8; 32],
    pub checkpoint_after: [u8; 32],
    pub runtime_generation: u64,
    pub observed_ms: u64,
}
impl ProviderCompactionReceipt {
    fn validate(&self) -> Result<()> {
        if self.checkpoint_before == [0; 32]
            || self.checkpoint_after == [0; 32]
            || self.checkpoint_before == self.checkpoint_after
            || self.runtime_generation == 0
            || [self.before, self.after]
                .into_iter()
                .flatten()
                .any(|n| n > 1_000_000_000)
            || match (self.outcome, self.before, self.after) {
                (ProviderCompactionOutcome::Completed, Some(a), Some(b)) => b >= a,
                (ProviderCompactionOutcome::NoReduction, Some(_), Some(_)) => false,
                (ProviderCompactionOutcome::CompletedUnmeasured, a, b) => {
                    a.is_some() && b.is_some()
                }
                _ => true,
            }
        {
            return Err(StoreError::InvalidEvent);
        }
        Ok(())
    }
}
pub const MAX_MESSAGE_BYTES: usize = 65_536;
pub const MAX_CONVERSATION_TITLE_BYTES: usize = 256;
fn valid_title(title: &str) -> bool {
    !title.is_empty()
        && title.len() <= MAX_CONVERSATION_TITLE_BYTES
        && title.trim() == title
        && !title.chars().any(char::is_control)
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
/// Reviewed local copy only. No Debug to avoid logging the message body.
pub struct HistoryDraft<'a> {
    pub id: &'a MessageId,
    pub role: MessageRole,
    pub body: &'a str,
}
fn integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StoreError::IntegerRange)
}
fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| StoreError::Integrity)
}
async fn persist_title(
    conn: &mut sqlx::SqliteConnection,
    uid: u32,
    chat: &ConversationId,
    title: &str,
) -> Result<()> {
    let rows = sqlx::query(include_str!("../queries/rename_conversation.sql"))
        .bind(i64::from(uid))
        .bind(chat.as_str())
        .bind(title)
        .execute(conn)
        .await?
        .rows_affected();
    if rows == 1 {
        Ok(())
    } else {
        Err(StoreError::HistoryUnavailable)
    }
}
fn page(limit: u32) -> Result<i64> {
    if limit == 0 || limit > MAX_PAGE {
        return Err(StoreError::InvalidHistory);
    }
    Ok(i64::from(limit))
}
async fn append_on(
    conn: &mut sqlx::SqliteConnection,
    uid: u32,
    chat: &ConversationId,
    id: &MessageId,
    role: MessageRole,
    body: &str,
    now: u64,
) -> Result<u64> {
    let appended: Option<i64> =
        sqlx::query_scalar(include_str!("../queries/append_conversation_message.sql"))
            .bind(i64::from(uid))
            .bind(chat.as_str())
            .bind(id.as_str())
            .bind(role.as_str())
            .bind(body)
            .bind(integer(now)?)
            .fetch_optional(&mut *conn)
            .await?;
    let seq = match appended {
        Some(seq) => seq,
        None => sqlx::query_scalar(include_str!("../queries/replay_message_receipt.sql"))
            .bind(i64::from(uid))
            .bind(chat.as_str())
            .bind(id.as_str())
            .bind(role.as_str())
            .bind(body)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(StoreError::HistoryUnavailable)?,
    };
    let seq = unsigned(seq)?;
    Ok(seq)
}

#[derive(Clone, PartialEq, Eq)]
pub enum ChatDescription {
    Absent,
    Live {
        title: Option<String>,
        last_sequence: u64,
    },
    Deleted,
}
impl Instance {
    /// Exact state including tombstone, without listing other chats or returning body text.
    pub async fn describe_conversation(
        &self,
        uid: u32,
        chat: &ConversationId,
    ) -> Result<ChatDescription> {
        let row:Option<(Option<String>,Option<i64>,Option<String>,i64)>=sqlx::query_as(
            "SELECT c.conversation_id,c.deleted_ms,t.title,coalesce((SELECT max(m.seq) FROM conversation_message m WHERE m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id),0) FROM local_owner l LEFT JOIN conversation c ON c.owner_id=l.owner_id AND c.conversation_id=?2 LEFT JOIN conversation_title t ON t.owner_id=c.owner_id AND t.conversation_id=c.conversation_id WHERE l.singleton=1 AND l.linux_uid=?1")
            .bind(i64::from(uid)).bind(chat.as_str()).fetch_optional(&self.pool).await?;
        let (id, deleted, title, last) = row.ok_or(StoreError::HistoryUnavailable)?;
        if id.is_none() {
            return Ok(ChatDescription::Absent);
        }
        if deleted.is_some() {
            return Ok(ChatDescription::Deleted);
        }
        if title.as_deref().is_some_and(|t| !valid_title(t)) {
            return Err(StoreError::Integrity);
        }
        Ok(ChatDescription::Live {
            title,
            last_sequence: unsigned(last)?,
        })
    }
    /// Explicit local owner and live conversation fence, including empty chats.
    pub async fn history_available(&self, uid: u32, chat: &ConversationId) -> Result<bool> {
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=? AND c.conversation_id=? AND c.deleted_ms IS NULL)")
            .bind(i64::from(uid)).bind(chat.as_str()).fetch_one(&self.pool).await?;
        Ok(n == 1)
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
    pub async fn create_named_conversation(
        &mut self,
        uid: u32,
        chat: &ConversationId,
        title: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_title(title) {
            return Err(StoreError::InvalidConversationTitle);
        }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(include_str!("../queries/create_conversation.sql"))
            .bind(i64::from(uid))
            .bind(chat.as_str())
            .bind(integer(now)?)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if rows != 1 {
            return Err(StoreError::HistoryUnavailable);
        }
        persist_title(&mut tx, uid, chat, title).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn rename_conversation(
        &mut self,
        uid: u32,
        chat: &ConversationId,
        title: &str,
    ) -> Result<()> {
        if !valid_title(title) {
            return Err(StoreError::InvalidConversationTitle);
        }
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
        let seq = append_on(&mut tx, uid, chat, id, role, body, now).await?;
        tx.commit().await?;
        Ok(seq)
    }
    /// Atomically append a bounded reviewed native history batch for the
    /// exact active canonical project/session binding. A failed item,
    /// mismatched receipt or order rolls back the entire batch.
    /// The caller still owns provider authentication and text review.
    pub async fn append_provider_history(
        &mut self,
        uid: u32,
        session: &SessionId,
        chat: &ConversationId,
        account: &ProviderAccountKey,
        revision: u64,
        native: &str,
        entries: &[HistoryDraft<'_>],
        now: u64,
    ) -> Result<Vec<u64>> {
        self.append_provider_messages(
            uid,
            session,
            chat,
            account,
            revision,
            native,
            None,
            entries,
            now,
            None,
            || now,
        )
        .await
    }

    /// The caller has reviewed completed assistant items and the exact native
    /// terminal. F01 also requires the immutable turn receipt in the same
    /// transaction as the messages. This does not mark the run completed.
    pub async fn append_provider_turn_text(
        &mut self,
        uid: u32,
        session: &SessionId,
        chat: &ConversationId,
        account: &ProviderAccountKey,
        revision: u64,
        native: &str,
        run: &RunId,
        turn: &str,
        entries: &[HistoryDraft<'_>],
        now: u64,
    ) -> Result<Vec<u64>> {
        if entries.len() > 128 || entries.iter().any(|e| e.role != MessageRole::Assistant) {
            return Err(StoreError::InvalidHistory);
        }
        self.append_provider_messages(
            uid,
            session,
            chat,
            account,
            revision,
            native,
            Some((run, turn)),
            entries,
            now,
            None,
            || now,
        )
        .await
    }

    /// Persist the exact reviewed assistant items and a fenced terminal
    /// event in ONE transaction. No recovery/unknown outcome, replay,
    /// partial response or arbitrary client state. The principal must
    /// already own the run and its actual verified native terminal.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_provider_terminal(
        &mut self,
        uid: u32,
        session: &SessionId,
        chat: &ConversationId,
        account: &ProviderAccountKey,
        revision: u64,
        native: &str,
        run: &RunId,
        turn: &str,
        entries: &[HistoryDraft<'_>],
        terminal: ProviderTerminalDraft,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Vec<u64>> {
        let now = clock();
        if terminal.expected_sequence == 0
            || terminal.native_observed_ms > now
            || now >= terminal.expires_ms
            || terminal.expires_ms - now > 120_000
            || !matches!(
                terminal.state,
                RunState::Completed | RunState::Failed | RunState::Cancelled
            )
            || terminal.state != RunState::Completed && !entries.is_empty()
            || entries.len() > 128
            || entries.iter().any(|e| e.role != MessageRole::Assistant)
        {
            return Err(StoreError::InvalidEvent);
        }
        self.append_provider_messages(
            uid,
            session,
            chat,
            account,
            revision,
            native,
            Some((run, turn)),
            entries,
            now,
            Some(terminal),
            clock,
        )
        .await
    }

    async fn append_provider_messages(
        &mut self,
        uid: u32,
        session: &SessionId,
        chat: &ConversationId,
        account: &ProviderAccountKey,
        revision: u64,
        native: &str,
        turn: Option<(&RunId, &str)>,
        entries: &[HistoryDraft<'_>],
        now: u64,
        terminal: Option<ProviderTerminalDraft>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Vec<u64>> {
        if entries.len() > 1024 {
            return Err(StoreError::InvalidHistory);
        }
        let mut ids = BTreeSet::new();
        let mut bytes = 0usize;
        for entry in entries {
            bytes = bytes
                .checked_add(entry.body.len())
                .ok_or(StoreError::InvalidHistory)?;
            if entry.body.is_empty()
                || entry.body.len() > MAX_MESSAGE_BYTES
                || entry.body.contains('\0')
                || bytes > 4 * 1024 * 1024
                || !ids.insert(entry.id.as_str())
            {
                return Err(StoreError::InvalidHistory);
            }
        }
        let mut tx = self.pool.begin().await?;
        let scope: Option<(String, String, String, String)> =
            sqlx::query_as(include_str!("../queries/browser_session_scope.sql"))
                .bind(i64::from(uid))
                .bind(session.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        if scope.as_ref().is_none_or(|(_, c, _, _)| c != chat.as_str()) {
            return Err(StoreError::InvalidScope);
        }
        let saved = crate::provider_sessions::inspect_on(&mut tx, uid, session, now)
            .await?
            .ok_or(StoreError::ProviderTransition)?;
        if saved.state != ProviderSessionState::Saved
            || saved.provider != ProviderKind::Codex
            || &saved.binding.account != account
            || saved.binding.capability_revision != revision
            || saved.binding.thread_ref != native
        {
            return Err(StoreError::ProviderTransition);
        }
        if let Some((run, turn)) = turn {
            let yes: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_turn_binding t JOIN local_owner l USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND t.session_id=? AND t.run_id=? AND t.turn_ref=?)")
                .bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str()).bind(turn)
                .fetch_one(&mut *tx).await?;
            if yes != 1 {
                return Err(StoreError::ProviderTransition);
            }
        }
        let mut event = None;
        let now = if let Some(finish) = terminal {
            let (run, _) = turn.ok_or(StoreError::InvalidEvent)?;
            let (owner, _, _, _) = scope.as_ref().ok_or(StoreError::InvalidScope)?;
            let row:Option<(String,i64,i64,String)>=sqlx::query_as(
                "SELECT correlation_id,created_ms,last_seq,state FROM run WHERE owner_id=? AND run_id=?")
                .bind(owner).bind(run.as_str()).fetch_optional(&mut *tx).await?;
            let (correlation, created, seq, state) = row.ok_or(StoreError::InvalidEvent)?;
            // This bridge handles the model-owned terminal only. An
            // unresolved tool/approval requires the owning state machine.
            if state != "model" || unsigned(seq)? != finish.expected_sequence {
                return Err(StoreError::InvalidEvent);
            }
            let at = crate::events::guarded_clock_in_tx(&mut tx, || Ok(clock())).await?;
            if at < now || at < finish.native_observed_ms || at >= finish.expires_ms {
                return Err(StoreError::InvalidEvent);
            }
            let seq = finish
                .expected_sequence
                .checked_add(1)
                .ok_or(StoreError::IntegerRange)?;
            event = Some(
                RunEvent::new(RunEventInput {
                    owner: OwnerId::parse(owner).map_err(|_| StoreError::Integrity)?,
                    run: run.clone(),
                    correlation: CorrelationId::parse(&correlation)
                        .map_err(|_| StoreError::Integrity)?,
                    version: Version::V1,
                    sequence: seq,
                    created_ms: unsigned(created)?,
                    timestamp_ms: at,
                    origin: Origin::ExternalProvider,
                    state: finish.state,
                })
                .map_err(|_| StoreError::InvalidEvent)?,
            );
            at
        } else {
            now
        };
        let mut sequences = Vec::with_capacity(entries.len());
        for entry in entries {
            let seq = append_on(&mut tx, uid, chat, entry.id, entry.role, entry.body, now).await?;
            if sequences.last().is_some_and(|last| *last >= seq) {
                return Err(StoreError::InvalidHistory);
            }
            sequences.push(seq);
        }
        if let Some(event) = event.as_ref() {
            let finish = terminal.ok_or(StoreError::InvalidEvent)?;
            let at = clock();
            if at < now || at >= finish.expires_ms {
                return Err(StoreError::InvalidEvent);
            }
            Instance::append_event_in_transaction(
                &mut tx,
                event,
                None,
                Some((finish.expected_sequence, RunState::Model)),
            )
            .await?;
            let after = clock();
            if after < at || after >= finish.expires_ms {
                return Err(StoreError::InvalidEvent);
            }
        }
        tx.commit().await?;
        Ok(sequences)
    }

    /// Preflight the exact separate maintenance run. No new run or
    /// synthetic turn is created and no provider effect is authorized.
    pub async fn review_provider_maintenance(
        &self,
        uid: u32,
        m: &ProviderMaintenance<'_>,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        maintenance_event(&mut tx, uid, m, now).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Publish a completed maintenance run only after independent native
    /// completion/checkpoint verification. The clock is sampled inside
    /// the same transaction as the predecessor and binding checks.
    pub async fn complete_provider_maintenance(
        &self,
        uid: u32,
        m: &ProviderMaintenance<'_>,
        receipt: &ProviderCompactionReceipt,
        expires_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<()> {
        receipt.validate()?;
        let mut tx = self.pool.begin().await?;
        let now = crate::events::guarded_clock_in_tx(&mut tx, || Ok(clock())).await?;
        if receipt.observed_ms > now || now >= expires_ms || expires_ms - now > 120_000 {
            return Err(StoreError::InvalidEvent);
        }
        let event = maintenance_event(&mut tx, uid, m, now).await?;
        let at = clock();
        if at < now || at >= expires_ms {
            return Err(StoreError::InvalidEvent);
        }
        Instance::append_event_in_transaction(
            &mut tx,
            &event,
            None,
            Some((m.expected_sequence, RunState::Model)),
        )
        .await?;
        sqlx::query("INSERT INTO provider_compaction_receipt(owner_id,run_id,session_id,previous_run_id,terminal_seq,outcome,before_tokens,after_tokens,checkpoint_before,checkpoint_after,runtime_generation,observed_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(event.owner().as_str()).bind(m.run.as_str()).bind(m.session.as_str()).bind(m.previous.as_str())
            .bind(integer(event.sequence())?).bind(receipt.outcome.as_str())
            .bind(receipt.before.map(integer).transpose()?).bind(receipt.after.map(integer).transpose()?)
            .bind(receipt.checkpoint_before.as_slice()).bind(receipt.checkpoint_after.as_slice())
            .bind(integer(receipt.runtime_generation)?).bind(integer(receipt.observed_ms)?)
            .execute(&mut *tx).await?;
        let at2 = clock();
        if at2 < at || at2 >= expires_ms {
            return Err(StoreError::InvalidEvent);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Historical read by trusted local owner and exact logical session/run.
    /// No current subscription or worker is inferred from this receipt.
    pub async fn provider_compaction_receipt(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
    ) -> Result<Option<ProviderCompactionReceipt>> {
        let row:Option<(String,Option<i64>,Option<i64>,Vec<u8>,Vec<u8>,i64,i64)>=sqlx::query_as(
            "SELECT c.outcome,c.before_tokens,c.after_tokens,c.checkpoint_before,c.checkpoint_after,c.runtime_generation,c.observed_ms FROM provider_compaction_receipt c JOIN local_owner l USING(owner_id) WHERE l.linux_uid=? AND c.session_id=? AND c.run_id=?")
            .bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str()).fetch_optional(&self.pool).await?;
        row.map(|(outcome, before, after, old, new, generation, observed)| {
            let receipt = ProviderCompactionReceipt {
                outcome: ProviderCompactionOutcome::parse(&outcome)?,
                before: before.map(unsigned).transpose()?,
                after: after.map(unsigned).transpose()?,
                checkpoint_before: old.try_into().map_err(|_| StoreError::Integrity)?,
                checkpoint_after: new.try_into().map_err(|_| StoreError::Integrity)?,
                runtime_generation: unsigned(generation)?,
                observed_ms: unsigned(observed)?,
            };
            receipt.validate().map_err(|_| StoreError::Integrity)?;
            Ok(receipt)
        })
        .transpose()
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
                if title.as_deref().is_some_and(|text| !valid_title(text)) {
                    return Err(StoreError::Integrity);
                }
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
    pub async fn list_project_conversations(
        &self,
        uid: u32,
        project: &ai_domain::ProjectId,
        after: Option<&ConversationId>,
        limit: u32,
    ) -> Result<Vec<ConversationSummary>> {
        let limit = page(limit)?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_project p USING(owner_id)
            JOIN owner_workspace w USING(owner_id,workspace_id) WHERE l.singleton=1 AND l.linux_uid=? AND p.project_id=? AND p.retired=0 AND w.retired=0)")
            .bind(i64::from(uid)).bind(project.as_str()).fetch_one(&self.pool).await?;
        if exists != 1 {
            return Err(StoreError::CatalogUnavailable);
        }
        let rows: Vec<(String, i64, Option<String>)> =
            sqlx::query_as(include_str!("../queries/list_project_conversations.sql"))
                .bind(i64::from(uid))
                .bind(project.as_str())
                .bind(after.map_or("", ConversationId::as_str))
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, created, title)| {
                if title.as_deref().is_some_and(|t| !valid_title(t)) {
                    return Err(StoreError::Integrity);
                }
                Ok(ConversationSummary {
                    id: ConversationId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    created_ms: unsigned(created)?,
                    title,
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

async fn maintenance_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    uid: u32,
    m: &ProviderMaintenance<'_>,
    now: u64,
) -> Result<RunEvent> {
    if m.previous == m.run || m.expected_sequence == 0 {
        return Err(StoreError::InvalidEvent);
    }
    let scope: Option<(String, String, String, String)> =
        sqlx::query_as(include_str!("../queries/browser_session_scope.sql"))
            .bind(i64::from(uid))
            .bind(m.session.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    let (owner, _, _, _) = scope.ok_or(StoreError::InvalidScope)?;
    let saved = crate::provider_sessions::inspect_on(tx, uid, m.session, now)
        .await?
        .ok_or(StoreError::ProviderTransition)?;
    if saved.state != ProviderSessionState::Saved
        || saved.provider != ProviderKind::Codex
        || &saved.binding.account != m.account
        || saved.binding.capability_revision != m.capability_revision
        || saved.binding.thread_ref != m.native
    {
        return Err(StoreError::ProviderTransition);
    }
    let previous:Option<String>=sqlx::query_scalar(
        "SELECT r.state FROM run r JOIN run_session b USING(owner_id,run_id) WHERE r.owner_id=? AND r.run_id=? AND b.session_id=?")
        .bind(&owner).bind(m.previous.as_str()).bind(m.session.as_str()).fetch_optional(&mut **tx).await?;
    if !matches!(
        previous.as_deref(),
        Some("completed" | "failed" | "cancelled")
    ) {
        return Err(StoreError::InvalidEvent);
    }
    let row:Option<(String,i64,i64,String)>=sqlx::query_as(
        "SELECT r.correlation_id,r.created_ms,r.last_seq,r.state FROM run r JOIN run_session b USING(owner_id,run_id) WHERE r.owner_id=? AND r.run_id=? AND b.session_id=? AND NOT EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=r.owner_id AND t.run_id=r.run_id)")
        .bind(&owner).bind(m.run.as_str()).bind(m.session.as_str()).fetch_optional(&mut **tx).await?;
    let (correlation, created, seq, state) = row.ok_or(StoreError::InvalidEvent)?;
    if state != "model" || unsigned(seq)? != m.expected_sequence {
        return Err(StoreError::InvalidEvent);
    }
    RunEvent::new(RunEventInput {
        owner: OwnerId::parse(&owner).map_err(|_| StoreError::Integrity)?,
        run: m.run.clone(),
        correlation: CorrelationId::parse(&correlation).map_err(|_| StoreError::Integrity)?,
        version: Version::V1,
        sequence: m
            .expected_sequence
            .checked_add(1)
            .ok_or(StoreError::IntegerRange)?,
        created_ms: unsigned(created)?,
        timestamp_ms: now,
        origin: Origin::ExternalProvider,
        state: RunState::Completed,
    })
    .map_err(|_| StoreError::InvalidEvent)
}
