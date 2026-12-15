use crate::{Instance, Result, StoreError, ProviderPrincipal};
use ai_domain::{ConversationId, CorrelationId, MessageId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, SessionId, Version};
use sha2::{Digest, Sha256};
use crate::history::{ImportMessage, MessageRole, MAX_MESSAGE_BYTES};

fn integer(value: u64) -> Result<i64> { i64::try_from(value).map_err(|_| StoreError::IntegerRange) }
fn unsigned(value: i64) -> Result<u64> { u64::try_from(value).map_err(|_| StoreError::Integrity) }
fn state_name(value: RunState) -> &'static str {
    match value {
        RunState::Queued => "queued", RunState::Preparing => "preparing", RunState::Model => "model",
        RunState::ToolRequest => "tool_request", RunState::Approval => "approval", RunState::RunningTool => "running_tool",
        RunState::Completed => "completed", RunState::Failed => "failed", RunState::Cancelled => "cancelled", RunState::Interrupted => "interrupted",
    }
}
fn parse_state(value: &str) -> Result<RunState> {
    match value {
        "queued" => Ok(RunState::Queued), "preparing" => Ok(RunState::Preparing), "model" => Ok(RunState::Model),
        "tool_request" => Ok(RunState::ToolRequest), "approval" => Ok(RunState::Approval), "running_tool" => Ok(RunState::RunningTool),
        "completed" => Ok(RunState::Completed), "failed" => Ok(RunState::Failed), "cancelled" => Ok(RunState::Cancelled),
        "interrupted" => Ok(RunState::Interrupted), _ => Err(StoreError::Integrity),
    }
}
fn origin_name(value: Origin) -> &'static str {
    match value { Origin::Local => "local", Origin::RemoteNode => "remote_node", Origin::ExternalProvider => "external_provider" }
}
fn parse_origin(value: &str) -> Result<Origin> {
    match value { "local" => Ok(Origin::Local), "remote_node" => Ok(Origin::RemoteNode), "external_provider" => Ok(Origin::ExternalProvider), _ => Err(StoreError::Integrity) }
}
fn terminal(value: RunState) -> bool {
    matches!(value, RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Interrupted)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord { pub event: RunEvent }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryReport { pub interrupted: u64, pub unknown_maintenance_jobs: u64 }

fn prompt_id(run: &RunId) -> Result<MessageId> {
    let mut hash = Sha256::new();
    hash.update(b"rust-ai/provider-user-message/v1");
    hash.update(run.as_str().as_bytes());
    MessageId::parse(&format!("prompt-{:x}", hash.finalize())).map_err(|_| StoreError::InvalidHistory)
}
struct ProviderPrompt<'a> {
    conversation: &'a ConversationId,
    text: &'a str,
    expected:Option<&'a crate::ProviderTranscript>,
}
struct ProviderCompletion<'a> {
    principal: ProviderPrincipal<'a>,
    session: &'a SessionId,
    conversation: &'a ConversationId,
    messages: &'a [ImportMessage],
    expected:Option<&'a crate::ProviderTranscript>,
}

impl Instance {
    /// Commit metadata and projection together. This is not the F06 state machine:
    /// only storage invariants are enforced here. Interrupted is recovery-only.
    pub async fn append_event(&self, event: &RunEvent) -> Result<()> {
        self.append_event_inner(event, None, None, None).await
    }
    /// Offline trusted caller: atomically create the first queued event and bind its session.
    /// UID must be obtained by the caller, never accepted as an IPC claim.
    pub async fn append_session_start(&mut self, uid: u32, session: &SessionId, event: &RunEvent) -> Result<()> {
        if event.sequence() != 1 || event.state() != RunState::Queued { return Err(StoreError::InvalidEvent); }
        self.append_event_inner(event, Some((ProviderPrincipal::Linux(uid), session)), None, None).await
    }

    /// Commit the exact user message, queued event and session binding as
    /// one unit BEFORE any grant or provider side effect. Run IDs are never
    /// reused; a duplicate start is not a request to execute again.
    pub async fn append_provider_start(&mut self, uid: u32, session: &SessionId,
        conversation: &ConversationId, event: &RunEvent, text: &str,
    ) -> Result<()> {
        self.append_provider_start_for(ProviderPrincipal::Linux(uid), session, conversation, event, text).await
    }
    pub async fn append_provider_start_for(&mut self, principal: ProviderPrincipal<'_>, session: &SessionId,
        conversation: &ConversationId, event: &RunEvent, text: &str,
    ) -> Result<()> {
        if event.sequence() != 1 || event.state() != RunState::Queued
            || event.origin() != Origin::ExternalProvider || text.is_empty()
            || text.len() > MAX_MESSAGE_BYTES || text.contains('\0') {
            return Err(StoreError::InvalidEvent);
        }
        self.append_event_inner(event, Some((principal, session)), None,
            Some(ProviderPrompt { conversation, text,expected:None })).await
    }
    /// Same atomic start, with compare-and-swap of the prior transcript.
    pub async fn append_provider_start_checked(&mut self,principal:ProviderPrincipal<'_>,session:&SessionId,
        conversation:&ConversationId,event:&RunEvent,text:&str,expected:&crate::ProviderTranscript)->Result<()>{
        if event.sequence()!=1||event.state()!=RunState::Queued||event.origin()!=Origin::ExternalProvider
            ||text.is_empty()||text.len()>MAX_MESSAGE_BYTES||text.contains('\0'){
            return Err(StoreError::InvalidEvent);
        }
        self.append_event_inner(event,Some((principal,session)),None,
            Some(ProviderPrompt{conversation,text,expected:Some(expected)})).await
    }

    /// Check exact persisted prompt under the owner/run/session binding,
    /// rather than trusting a replacement string supplied at dispatch.
    pub async fn provider_prompt_matches(&self, uid: u32, owner: &OwnerId, run: &RunId,
        session: &SessionId, conversation: &ConversationId, text: &str,
    ) -> Result<bool> {
        self.provider_prompt_matches_for(ProviderPrincipal::Linux(uid), owner, run, session, conversation, text).await
    }
    pub async fn provider_prompt_matches_for(&self, principal: ProviderPrincipal<'_>, owner: &OwnerId, run: &RunId,
        session: &SessionId, conversation: &ConversationId, text: &str,
    ) -> Result<bool> {
        Ok(self.provider_queued_transcript(principal,owner,run,session,conversation,text).await?.is_some())
    }
    /// In the same read transaction verify the exact queued prompt is the
    /// final message and capture the prefix used for final publication.
    pub async fn provider_queued_transcript(&self,principal:ProviderPrincipal<'_>,owner:&OwnerId,
        run:&RunId,session:&SessionId,conversation:&ConversationId,text:&str)
        ->Result<Option<crate::ProviderTranscript>>{
        if text.is_empty()||text.len()>MAX_MESSAGE_BYTES||text.contains('\0'){return Ok(None);}
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Ok(None);}
        let id=prompt_id(run)?;
        let ok: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM run r
             JOIN run_session b ON b.owner_id=r.owner_id AND b.run_id=r.run_id
             JOIN conversation_session s ON s.owner_id=b.owner_id AND s.session_id=b.session_id
             JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
             JOIN conversation_message m ON m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id
             WHERE r.owner_id=?1 AND r.run_id=?2
             AND s.session_id=?3 AND s.conversation_id=?4 AND c.deleted_ms IS NULL AND s.closed_ms IS NULL
             AND r.state='queued' AND r.last_seq=1 AND m.message_id=?5 AND m.role='user' AND m.body=?6
             AND m.seq=(SELECT max(last.seq) FROM conversation_message last
                 WHERE last.owner_id=m.owner_id AND last.conversation_id=m.conversation_id))")
            .bind(owner.as_str()).bind(run.as_str()).bind(session.as_str())
            .bind(conversation.as_str()).bind(id.as_str()).bind(text).fetch_one(&mut *tx).await?;
        let value=if ok==1{
            Some(crate::history::provider_transcript_in(&mut *tx,owner.as_str(),conversation.as_str()).await?)
        }else{None};
        tx.commit().await?;
        Ok(value)
    }

    /// Final broker receipt has already been accepted by the trusted local
    /// caller. Commit assistant messages and the clean terminal event in
    /// the SAME SQLite transaction. Reject stale session, wrong owner,
    /// duplicate message, or replay without publishing partial history.
    pub async fn complete_provider_run(&mut self, uid: u32, session: &SessionId,
        conversation: &ConversationId, event: &RunEvent, messages: &[ImportMessage],
    ) -> Result<()> {
        self.complete_provider_run_for(ProviderPrincipal::Linux(uid), session, conversation, event, messages).await
    }
    pub async fn complete_provider_run_for(&mut self, principal: ProviderPrincipal<'_>, session: &SessionId,
        conversation: &ConversationId, event: &RunEvent, messages: &[ImportMessage],
    ) -> Result<()> {
        self.complete_provider_run_inner(principal,session,conversation,event,messages,None).await
    }
    /// Publish only against the exact post-queue transcript. Any intervening
    /// edit or append leaves the run Preparing for explicit reconciliation.
    pub async fn complete_provider_run_checked(&mut self,principal:ProviderPrincipal<'_>,session:&SessionId,
        conversation:&ConversationId,event:&RunEvent,messages:&[ImportMessage],
        expected:&crate::ProviderTranscript)->Result<()>{
        self.complete_provider_run_inner(principal,session,conversation,event,messages,Some(expected)).await
    }
    async fn complete_provider_run_inner(&mut self,principal:ProviderPrincipal<'_>,session:&SessionId,
        conversation:&ConversationId,event:&RunEvent,messages:&[ImportMessage],
        expected:Option<&crate::ProviderTranscript>)->Result<()>{
        if event.origin() != Origin::ExternalProvider
            || !matches!(event.state(), RunState::Completed | RunState::Failed | RunState::Cancelled)
            || messages.len() > 64 {
            return Err(StoreError::InvalidEvent);
        }
        let mut bytes = 0usize;
        let mut ids = std::collections::HashSet::new();
        for message in messages {
            bytes = bytes.checked_add(message.body.len()).ok_or(StoreError::InvalidHistory)?;
            if message.role != MessageRole::Assistant || message.body.is_empty()
                || message.body.len() > MAX_MESSAGE_BYTES || message.body.contains('\0')
                || message.created_ms < event.created_ms() || message.created_ms > event.timestamp_ms()
                || !ids.insert(message.id.as_str()) || bytes > 4 * 1024 * 1024
            {
                return Err(StoreError::InvalidHistory);
            }
        }
        self.append_event_inner(event, None, Some(ProviderCompletion {
            principal, session, conversation, messages,expected,
        }), None).await
    }
    async fn append_event_inner(&self, event: &RunEvent, binding: Option<(ProviderPrincipal<'_>, &SessionId)>,
        completion: Option<ProviderCompletion<'_>>, prompt: Option<ProviderPrompt<'_>>) -> Result<()> {
        if event.version() != Version::V1 || event.state() == RunState::Interrupted { return Err(StoreError::InvalidEvent); }
        let seq = integer(event.sequence())?;
        let created = integer(event.created_ms())?;
        let timestamp = integer(event.timestamp_ms())?;
        let owner = event.owner().as_str();
        let run = event.run().as_str();
        let correlation = event.correlation().as_str();
        let state = state_name(event.state());
        let mut tx = self.pool.begin().await?;
        if let Some((principal,_))=binding {
            if !principal.matches(&mut *tx,event.owner()).await? {return Err(StoreError::RunBinding);}
        }
        let existing: Option<(String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT correlation_id,created_ms,last_seq,last_ms,state FROM run WHERE owner_id=? AND run_id=?")
            .bind(owner).bind(run).fetch_optional(&mut *tx).await?;
        if let Some(c) = &completion {
            if !c.principal.matches(&mut *tx,event.owner()).await? {return Err(StoreError::RunBinding);}
            // Validate run/session/conversation and owner inside the write
            // transaction. The exact predecessor must still be Preparing.
            let eligible: i64 = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM run r
                 JOIN run_session b ON b.owner_id=r.owner_id AND b.run_id=r.run_id
                 JOIN conversation_session s ON s.owner_id=b.owner_id AND s.session_id=b.session_id
                 JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
                 WHERE r.owner_id=?1 AND r.run_id=?2
                 AND s.session_id=?3 AND s.conversation_id=?4 AND r.state='preparing'
                 AND r.last_seq=?5 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL)")
                .bind(owner).bind(run).bind(c.session.as_str())
                .bind(c.conversation.as_str()).bind(seq.checked_sub(1).ok_or(StoreError::InvalidEvent)?)
                .fetch_one(&mut *tx).await?;
            if eligible != 1 { return Err(StoreError::RunBinding); }
            if let Some(expected)=c.expected{
                let current=crate::history::provider_transcript_in(&mut *tx,owner,c.conversation.as_str()).await?;
                if current.tail!=expected.tail||current.fingerprints!=expected.fingerprints{
                    return Err(StoreError::HistoryUnavailable);
                }
                // The exact run prompt must still be the final user
                // message before appending the provider response.
                let id=prompt_id(event.run())?;
                let tail:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_message
                    WHERE owner_id=?1 AND conversation_id=?2 AND message_id=?3 AND seq=?4 AND role='user')")
                    .bind(owner).bind(c.conversation.as_str()).bind(id.as_str()).bind(integer(expected.tail)?)
                    .fetch_one(&mut *tx).await?;
                if tail!=1{return Err(StoreError::HistoryUnavailable);}
            }
        }
        match existing {
            None => {
                if completion.is_some() || seq != 1 || event.state() != RunState::Queued { return Err(StoreError::InvalidEvent); }
                sqlx::query("INSERT INTO run(owner_id,run_id,correlation_id,created_ms,last_ms,last_seq,state) VALUES(?,?,?,?,?,?,?)")
                    .bind(owner).bind(run).bind(correlation).bind(created).bind(timestamp).bind(seq).bind(state)
                    .execute(&mut *tx).await?;
                if let Some((_, session)) = binding {
                    let changed = sqlx::query(include_str!("../queries/bind_provider_run_session.sql"))
                        .bind(owner).bind(run).bind(session.as_str())
                        .execute(&mut *tx).await?.rows_affected();
                    if changed != 1 { return Err(StoreError::RunBinding); }
                }
            }
            Some((prior_correlation, prior_created, last, last_ms, prior_state)) => {
                if binding.is_some() || prior_correlation != correlation || prior_created != created || last.checked_add(1) != Some(seq)
                    || timestamp < last_ms || terminal(parse_state(&prior_state)?) || event.state() == RunState::Queued {
                    return Err(StoreError::InvalidEvent);
                }
                let update = sqlx::query("UPDATE run SET last_ms=?,last_seq=?,state=? WHERE owner_id=? AND run_id=? AND last_seq=?")
                    .bind(timestamp).bind(seq).bind(state).bind(owner).bind(run).bind(last).execute(&mut *tx).await?;
                if update.rows_affected() != 1 { return Err(StoreError::InvalidEvent); }
            }
        }
        sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) VALUES(?,?,?,?,1,0,?,?)")
            .bind(owner).bind(run).bind(seq).bind(timestamp).bind(origin_name(event.origin())).bind(state)
            .execute(&mut *tx).await?;
        if let Some(prompt) = prompt {
            let (_, session) = binding.ok_or(StoreError::RunBinding)?;
            let matched: i64 = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM run_session b
                 JOIN conversation_session s ON s.owner_id=b.owner_id AND s.session_id=b.session_id
                 JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
                 WHERE b.owner_id=?1 AND b.run_id=?2 AND s.session_id=?3 AND s.conversation_id=?4
                 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL)")
                .bind(owner).bind(run).bind(session.as_str()).bind(prompt.conversation.as_str())
                .fetch_one(&mut *tx).await?;
            if matched != 1 { return Err(StoreError::RunBinding); }
            if let Some(expected)=prompt.expected{
                let current=crate::history::provider_transcript_in(&mut *tx,owner,prompt.conversation.as_str()).await?;
                if current.tail!=expected.tail||current.fingerprints!=expected.fingerprints{
                    return Err(StoreError::HistoryUnavailable);
                }
            }
            let id = prompt_id(event.run())?;
            let saved: Option<i64> = sqlx::query_scalar(include_str!("../queries/append_provider_message.sql"))
                .bind(owner).bind(prompt.conversation.as_str()).bind(id.as_str())
                .bind("user").bind(prompt.text).bind(timestamp).fetch_optional(&mut *tx).await?;
            if saved.is_none() { return Err(StoreError::HistoryUnavailable); }
        }
        if let Some(c) = completion {
            for message in c.messages {
                let seq: Option<i64> = sqlx::query_scalar(include_str!("../queries/append_provider_message.sql"))
                    .bind(owner).bind(c.conversation.as_str())
                    .bind(message.id.as_str()).bind(message.role.as_str()).bind(&message.body)
                    .bind(integer(message.created_ms)?).fetch_optional(&mut *tx).await?;
                if seq.is_none() { return Err(StoreError::HistoryUnavailable); }
            }
        }
        tx.commit().await?;
        Ok(())
    }
    /// Bounded per-run replay, owner scoped. Owner ID is not a credential.
    /// The caller must be trusted until authenticated IPC is implemented.
    pub async fn events_after(&self, owner: &OwnerId, run: &RunId, after: u64, limit: u32) -> Result<Vec<EventRecord>> {
        // Provisional internal safety ceiling, not a product quota.
        if limit == 0 || limit > 1024 { return Err(StoreError::IntegerRange); }
        let rows: Vec<(String, i64, i64, i64, String, String, i64, i64)> = sqlx::query_as(
            "SELECT r.correlation_id,r.created_ms,e.seq,e.timestamp_ms,e.origin,e.state,e.version_major,e.version_minor \
             FROM run_event e JOIN run r ON r.owner_id=e.owner_id AND r.run_id=e.run_id \
             WHERE e.owner_id=? AND e.run_id=? AND e.seq>? ORDER BY e.seq LIMIT ?")
            .bind(owner.as_str()).bind(run.as_str()).bind(integer(after)?).bind(i64::from(limit)).fetch_all(&self.pool).await?;
        let mut previous_seq = after;
        let mut previous_timestamp = None;
        rows.into_iter().map(|(correlation, created, seq, timestamp, origin, state, major, minor)| {
            let seq = unsigned(seq)?;
            let timestamp = unsigned(timestamp)?;
            if (major, minor) != (1, 0) || previous_seq.checked_add(1) != Some(seq)
                || previous_timestamp.is_some_and(|prior| timestamp < prior) {
                return Err(StoreError::Integrity);
            }
            previous_seq = seq;
            previous_timestamp = Some(timestamp);
            let event = RunEvent::new(RunEventInput {
                run: run.clone(), owner: owner.clone(), correlation: CorrelationId::parse(&correlation).map_err(|_| StoreError::Integrity)?,
                version: Version::V1, sequence: seq, created_ms: unsigned(created)?, timestamp_ms: timestamp,
                origin: parse_origin(&origin)?, state: parse_state(&state)?,
            }).map_err(|_| StoreError::Integrity)?;
            Ok(EventRecord { event })
        }).collect()
    }
    /// Called only on startup, while holding the exclusive lease, before any work
    /// is admitted. No tool/action is replayed. Queued work is left untouched.
    pub async fn recover_interrupted(&self, now_ms: u64) -> Result<RecoveryReport> {
        let now = integer(now_ms)?;
        let mut tx = self.pool.begin().await?;
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/recovery_preflight.sql"))
            .fetch_one(&mut *tx).await?;
        if bad != 0 { return Err(StoreError::Integrity); }
        let bad: i64 = sqlx::query_scalar(include_str!("../queries/run_session_integrity.sql")).fetch_one(&mut *tx).await?;
        if bad != 0 { return Err(StoreError::Integrity); }
        let insert = sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) \
            SELECT owner_id,run_id,last_seq+1,max(last_ms,?),1,0,'local','interrupted' FROM run \
            WHERE state IN ('preparing','model','tool_request','approval','running_tool')")
            .bind(now).execute(&mut *tx).await?;
        let update = sqlx::query("UPDATE run SET last_seq=last_seq+1,last_ms=max(last_ms,?),state='interrupted' \
            WHERE state IN ('preparing','model','tool_request','approval','running_tool')")
            .bind(now).execute(&mut *tx).await?;
        if insert.rows_affected() != update.rows_affected() { return Err(StoreError::Integrity); }
        let jobs = sqlx::query(include_str!("../queries/recover_check_jobs.sql"))
            .bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(RecoveryReport { interrupted: update.rows_affected(), unknown_maintenance_jobs: jobs.rows_affected() })
    }
}

/// Local provider recovery after independently verified physical absence.
/// Unlike general startup recovery, this also retires persisted provider
/// prompts which never left Queued. It does not re-dispatch them.
impl Instance {
    pub async fn recover_provider_runs(&mut self, principal:ProviderPrincipal<'_>,
        owner:&OwnerId,now_ms:u64)->Result<u64>{
        let now=integer(now_ms)?;
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Err(StoreError::OwnerBinding);}
        let bad:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM run r JOIN run_event first
             ON first.owner_id=r.owner_id AND first.run_id=r.run_id AND first.seq=1
             WHERE r.owner_id=?1 AND first.origin='external_provider'
             AND r.state IN ('queued','preparing','model','tool_request','approval','running_tool')
             AND (r.last_seq=9223372036854775807 OR r.last_seq<1
              OR (r.state='queued' AND r.last_seq<>1)
              OR NOT EXISTS(SELECT 1 FROM run_event e WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id
                AND e.seq=r.last_seq AND e.state=r.state AND e.timestamp_ms=r.last_ms)
              OR EXISTS(SELECT 1 FROM run_event e WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq>r.last_seq)))")
            .bind(owner.as_str()).fetch_one(&mut *tx).await?;
        let integrity:i64=sqlx::query_scalar(include_str!("../queries/run_session_integrity.sql"))
            .fetch_one(&mut *tx).await?;
        if bad!=0||integrity!=0{return Err(StoreError::Integrity);}
        let inserted=sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state)
            SELECT r.owner_id,r.run_id,r.last_seq+1,max(r.last_ms,?2),1,0,'local','interrupted'
            FROM run r JOIN run_event first ON first.owner_id=r.owner_id AND first.run_id=r.run_id AND first.seq=1
            WHERE r.owner_id=?1 AND first.origin='external_provider'
            AND r.state IN ('queued','preparing','model','tool_request','approval','running_tool')")
            .bind(owner.as_str()).bind(now).execute(&mut *tx).await?.rows_affected();
        let updated=sqlx::query("UPDATE run SET last_seq=last_seq+1,last_ms=max(last_ms,?2),state='interrupted'
            WHERE owner_id=?1 AND state IN ('queued','preparing','model','tool_request','approval','running_tool')
            AND EXISTS(SELECT 1 FROM run_event first WHERE first.owner_id=run.owner_id AND first.run_id=run.run_id
                AND first.seq=1 AND first.origin='external_provider')")
            .bind(owner.as_str()).bind(now).execute(&mut *tx).await?.rows_affected();
        if inserted!=updated{return Err(StoreError::Integrity);}
        tx.commit().await?;
        Ok(updated)
    }
}
