//! Atomic offline import of an already terminal harness history.
//! Caller is trusted in-process, must hold the exclusive Instance lease,
//! authenticate the OS principal, and stop the journal writer first.
//! No new tables, no execution, no re-opening terminal runs. Only coarse
//! run events are projected; receipts and raw outputs are not imported.
use crate::{Instance, Result, StoreError};
use ai_domain::{
    ConversationId, Origin, ProjectId, RunEvent, RunState, SessionId, Version, WorkspaceId,
};

pub const MAX_HARNESS_EVENTS: usize = 8194;

pub struct HarnessHistoryScope<'a> {
    pub uid: u32,
    pub session: &'a SessionId,
    pub workspace: &'a WorkspaceId,
    pub project: &'a ProjectId,
    pub conversation: &'a ConversationId,
}

fn name(s: RunState) -> &'static str {
    match s {
        RunState::Queued => "queued",
        RunState::Preparing => "preparing",
        RunState::Model => "model",
        RunState::ToolRequest => "tool_request",
        RunState::Approval => "approval",
        RunState::RunningTool => "running_tool",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Interrupted => "interrupted",
    }
}
fn terminal(s: RunState) -> bool {
    matches!(
        s,
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Interrupted
    )
}
fn next(a: RunState, b: RunState) -> bool {
    use RunState::*;
    matches!(
        (a, b),
        (Queued, Preparing | Model)
            | (Preparing, Model)
            | (Model, ToolRequest | Completed)
            | (ToolRequest, Approval | RunningTool)
            | (Approval, RunningTool)
            | (RunningTool, Model)
            | (
                Preparing | Model | ToolRequest | Approval | RunningTool,
                Failed | Cancelled | Interrupted,
            )
    )
}
fn integer(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| StoreError::IntegerRange)
}

fn validate(events: &[RunEvent]) -> Result<()> {
    let first = events.first().ok_or(StoreError::InvalidEvent)?;
    let last = events.last().ok_or(StoreError::InvalidEvent)?;
    if !(3..=MAX_HARNESS_EVENTS).contains(&events.len())
        || first.state() != RunState::Queued
        || !terminal(last.state())
    {
        return Err(StoreError::InvalidEvent);
    }
    for (i, e) in events.iter().enumerate() {
        integer(e.timestamp_ms())?;
        if e.sequence() != i as u64 + 1
            || e.owner() != first.owner()
            || e.run() != first.run()
            || e.correlation() != first.correlation()
            || e.created_ms() != first.created_ms()
            || e.origin() != Origin::Local
            || e.version() != Version::V1
        {
            return Err(StoreError::InvalidEvent);
        }
        if i > 0 {
            let p = &events[i - 1];
            if e.timestamp_ms() < p.timestamp_ms() || !next(p.state(), e.state()) {
                return Err(StoreError::InvalidEvent);
            }
        }
    }
    Ok(())
}

impl Instance {
    /// Explicit operator-only import. Compare the *entire* existing event
    /// prefix and its run projection, then append the missing suffix in one
    /// transaction. Existing runs must already be linked to the exact
    /// session and project under the authenticated local owner. No run is
    /// created and no active/terminal state is overwritten on mismatch.
    /// Exact repeat is idempotent (returns zero); conflicting terminal
    /// histories fail. Interrupted is permitted only as the final historical
    /// state, never as a live dispatch. All effects remain outside this API.
    pub async fn import_terminal_harness_history(
        &mut self,
        scope: HarnessHistoryScope<'_>,
        events: &[RunEvent],
    ) -> Result<usize> {
        validate(events)?;
        let first = &events[0];
        let last = events.last().ok_or(StoreError::InvalidEvent)?;
        let owner = first.owner().as_str();
        let run = first.run().as_str();
        let mut tx = self.pool.begin().await?;
        // Join the authoritative local owner, immutable run/session and
        // conversation/project links within the same transaction. Require
        // the project association: unscoped chats cannot establish workspace.
        type Projection = (String, i64, i64, i64, String, Option<i64>);
        let row:Option<Projection>=sqlx::query_as(
            "SELECT r.correlation_id,r.created_ms,r.last_seq,r.last_ms,r.state,s.closed_ms \
             FROM run r JOIN local_owner l USING(owner_id) \
             JOIN run_session b USING(owner_id,run_id) \
             JOIN conversation_session s USING(owner_id,session_id) \
             JOIN conversation_project cp ON cp.owner_id=s.owner_id AND cp.conversation_id=s.conversation_id \
             JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id \
             WHERE l.singleton=1 AND l.linux_uid=? AND r.owner_id=? AND r.run_id=? \
             AND b.session_id=? AND s.conversation_id=? AND p.workspace_id=? AND p.project_id=?")
            .bind(i64::from(scope.uid)).bind(owner).bind(run).bind(scope.session.as_str())
            .bind(scope.conversation.as_str()).bind(scope.workspace.as_str()).bind(scope.project.as_str())
            .fetch_optional(&mut *tx).await?;
        let (correlation, created, seq, last_ms, state, closed) =
            row.ok_or(StoreError::RunBinding)?;
        if correlation != first.correlation().as_str() || created != integer(first.created_ms())? {
            return Err(StoreError::InvalidEvent);
        }
        let count = usize::try_from(seq).map_err(|_| StoreError::Integrity)?;
        if count == 0 || count > events.len() {
            return Err(StoreError::InvalidEvent);
        }
        type EventRow = (i64, i64, i64, i64, String, String);
        let rows: Vec<EventRow> = sqlx::query_as(
            "SELECT seq,timestamp_ms,version_major,version_minor,origin,state \
             FROM run_event WHERE owner_id=? AND run_id=? ORDER BY seq LIMIT ?",
        )
        .bind(owner)
        .bind(run)
        .bind((MAX_HARNESS_EVENTS + 1) as i64)
        .fetch_all(&mut *tx)
        .await?;
        if rows.len() != count {
            return Err(StoreError::Integrity);
        }
        for (row, event) in rows.iter().zip(events) {
            let (n, ms, major, minor, origin, s) = row;
            if *n != integer(event.sequence())?
                || *ms != integer(event.timestamp_ms())?
                || (*major, *minor) != (1, 0)
                || origin != "local"
                || s != name(event.state())
            {
                return Err(StoreError::InvalidEvent);
            }
        }
        let prior = &events[count - 1];
        if last_ms != integer(prior.timestamp_ms())? || state != name(prior.state()) {
            return Err(StoreError::Integrity);
        }
        if count == events.len() {
            tx.commit().await?;
            return Ok(0);
        }
        if terminal(prior.state()) || closed.is_some() {
            return Err(StoreError::InvalidEvent);
        }
        // Compare-and-swap the projection and insert the complete suffix.
        // A conflict/SQL failure rolls back both; no partial import is visible.
        let changed = sqlx::query(
            "UPDATE run SET last_seq=?,last_ms=?,state=? \
            WHERE owner_id=? AND run_id=? AND last_seq=? AND last_ms=? AND state=?",
        )
        .bind(integer(last.sequence())?)
        .bind(integer(last.timestamp_ms())?)
        .bind(name(last.state()))
        .bind(owner)
        .bind(run)
        .bind(seq)
        .bind(last_ms)
        .bind(&state)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed != 1 {
            return Err(StoreError::InvalidEvent);
        }
        for event in &events[count..] {
            sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) \
                VALUES(?,?,?,?,1,0,'local',?)")
                .bind(owner).bind(run).bind(integer(event.sequence())?)
                .bind(integer(event.timestamp_ms())?).bind(name(event.state()))
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(events.len() - count)
    }
}
