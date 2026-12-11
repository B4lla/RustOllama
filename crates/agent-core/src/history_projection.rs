//! Explicit terminal journal projection into the existing F01 run history.
//! No migration, secondary database, automatic recovery, effect replay or
//! authorization from model data. Detailed receipts remain in the journal.
//! The caller owns the verified local principal and stopped journal writer.
use crate::journal::{self, Identity, State};
use ai_domain::{
    ConversationId, Origin, ProjectId, RunEvent, RunEventInput, RunState, SessionId, Version,
    WorkspaceId,
};
use ai_persistence::{HarnessHistoryScope, Instance, MAX_HARNESS_EVENTS, StoreError};
use std::io::Read;

#[derive(Debug)]
pub enum Error {
    Journal(journal::JournalError),
    Store(StoreError),
    Identity,
    Clock,
    NonTerminal,
    Invalid,
}
impl From<journal::JournalError> for Error {
    fn from(e: journal::JournalError) -> Self {
        Self::Journal(e)
    }
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

pub struct Projection {
    pub events: Vec<RunEvent>,
    pub requires_reconciliation: bool,
    pub usage_known: bool,
    pub confirmed_tokens: u64,
    pub receipt_count: usize,
}
fn state(s: State) -> RunState {
    match s {
        State::Model => RunState::Model,
        State::ToolRequest => RunState::ToolRequest,
        State::Approval => RunState::Approval,
        State::RunningTool => RunState::RunningTool,
        State::Completed => RunState::Completed,
        State::Failed => RunState::Failed,
        State::Cancelled => RunState::Cancelled,
        State::Interrupted => RunState::Interrupted,
    }
}
fn terminal(s: State) -> bool {
    matches!(
        s,
        State::Completed | State::Failed | State::Cancelled | State::Interrupted
    )
}
fn valid_ids(expected: &Identity, queued: &RunEvent) -> Result<()> {
    if expected.run != queued.run().as_str()
        || expected.owner != queued.owner().as_str()
        || queued.state() != RunState::Queued
        || queued.sequence() != 1
        || queued.version() != Version::V1
        || queued.origin() != Origin::Local
    {
        return Err(Error::Identity);
    }
    // A project-scoped conversation is required because the current F01
    // schema does not record a workspace for unlinked conversations.
    WorkspaceId::parse(&expected.workspace).map_err(|_| Error::Identity)?;
    ProjectId::parse(expected.project.as_deref().ok_or(Error::Identity)?)
        .map_err(|_| Error::Identity)?;
    ConversationId::parse(expected.conversation.as_deref().ok_or(Error::Identity)?)
        .map_err(|_| Error::Identity)?;
    Ok(())
}

/// Read and verify the actual journal bytes here, not a caller-constructed
/// Recovery. The explicit UTC anchor maps the original monotonic elapsed
/// clock to stored event time; it must be retained by the trusted host.
/// This does not establish journal authenticity or protect against rollback.
pub fn preview(
    reader: impl Read,
    expected: &Identity,
    queued: &RunEvent,
    utc_origin_ms: u64,
) -> Result<Projection> {
    valid_ids(expected, queued)?;
    if utc_origin_ms < queued.timestamp_ms() {
        return Err(Error::Clock);
    }
    let recovered = journal::recover(reader, expected)?;
    // Incomplete runs belong to supervisor recovery, not this importer.
    // Never manufacture a terminal event from a truncated/live journal.
    if !terminal(recovered.last.state) {
        return Err(Error::NonTerminal);
    }
    let mut events = vec![queued.clone()];
    let mut previous = RunState::Queued;
    let mut receipt_count = 0usize;
    for r in &recovered.records {
        if r.receipt.is_some() {
            receipt_count += 1;
        }
        let s = state(r.state);
        if s == previous {
            continue;
        }
        let timestamp = utc_origin_ms
            .checked_add(r.elapsed_ms)
            .ok_or(Error::Clock)?;
        if timestamp > i64::MAX as u64 || events.len() >= MAX_HARNESS_EVENTS {
            return Err(Error::Clock);
        }
        events.push(
            RunEvent::new(RunEventInput {
                run: queued.run().clone(),
                owner: queued.owner().clone(),
                correlation: queued.correlation().clone(),
                created_ms: queued.created_ms(),
                sequence: events.len() as u64 + 1,
                timestamp_ms: timestamp,
                origin: Origin::Local,
                version: Version::V1,
                state: s,
            })
            .map_err(|_| Error::Invalid)?,
        );
        previous = s;
    }
    Ok(Projection {
        events,
        requires_reconciliation: recovered.requires_reconciliation,
        usage_known: recovered.usage_known,
        confirmed_tokens: recovered.last.confirmed_tokens,
        receipt_count,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub appended: usize,
    pub event_count: usize,
    pub requires_reconciliation: bool,
    pub usage_known: bool,
    pub confirmed_tokens: u64,
    pub receipt_count: usize,
}

/// Explicit operator action using the existing database lease. The queued
/// event must already exist and match exactly. Scope and historical prefix
/// are rechecked transactionally by F01. A repeated import is idempotent.
/// A reconciliation flag is surfaced to the caller, not persisted as
/// fabricated success or proof of physical cancellation.
pub async fn import(
    db: &mut Instance,
    uid: u32,
    session: &SessionId,
    reader: impl Read,
    expected: &Identity,
    queued: &RunEvent,
    utc_origin_ms: u64,
) -> Result<Imported> {
    let projection = preview(reader, expected, queued, utc_origin_ms)?;
    let workspace = WorkspaceId::parse(&expected.workspace).map_err(|_| Error::Identity)?;
    let project = ProjectId::parse(expected.project.as_deref().ok_or(Error::Identity)?)
        .map_err(|_| Error::Identity)?;
    let conversation =
        ConversationId::parse(expected.conversation.as_deref().ok_or(Error::Identity)?)
            .map_err(|_| Error::Identity)?;
    let appended = db
        .import_terminal_harness_history(
            HarnessHistoryScope {
                uid,
                session,
                workspace: &workspace,
                project: &project,
                conversation: &conversation,
            },
            &projection.events,
        )
        .await?;
    Ok(Imported {
        appended,
        event_count: projection.events.len(),
        requires_reconciliation: projection.requires_reconciliation,
        usage_known: projection.usage_known,
        confirmed_tokens: projection.confirmed_tokens,
        receipt_count: projection.receipt_count,
    })
}
