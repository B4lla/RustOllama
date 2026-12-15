//! Principal-local integration of the brokered Codex driver into the
//! daemon's existing run/session persistence. No public IPC or CLI route
//! is enabled until the F01 authority/registry and OS host are installed.
use ai_domain::{MessageId, Origin, RunEvent, RunEventInput, RunId, RunState, SessionId, Version};
use ai_persistence::{ImportMessage, Instance, MessageRole, ProviderPrincipal, StoreError};
use sha2::{Digest, Sha256};
use ai_provider_gateway::{
    codex::{self, account_registry::Registry, anchor_store::Protection,
        profile_journal::{AnchorStore, Journal}, wire_v2::{self, journal_host, startup}},
    credential_broker::host::{self, codex_runner},
    credential_vault::OsStore,
    lifecycle::{Pool, sessions::Book, process::{admission, retirement, turn_driver}},
};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug)]
pub enum Error {
    Storage(StoreError),
    Clock(host::Error),
    Review,
    Registry(ai_provider_gateway::lifecycle::process::Error),
    Driver(codex_runner::Error),
    /// The broker and physical driver have completed but F01 event
    /// publication failed. Never replay the provider request automatically.
    Publication(StoreError),
    PublicationClock(host::Error),
    PublicationContract,
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self { Self::Storage(e) }
}
fn next_event(previous: &RunEvent, state: RunState, now: u64) -> Result<RunEvent, Error> {
    if now < previous.timestamp_ms() { return Err(Error::Review); }
    RunEvent::new(RunEventInput {
        run: previous.run().clone(), owner: previous.owner().clone(),
        correlation: previous.correlation().clone(), version: Version::V1,
        sequence: previous.sequence().checked_add(1).ok_or(Error::Review)?,
        created_ms: previous.created_ms(), timestamp_ms: now,
        origin: Origin::ExternalProvider, state,
    }).map_err(|_| Error::Review)
}
fn message_id(run: &RunId, index: usize) -> Result<MessageId, Error> {
    let mut digest = Sha256::new();
    digest.update(b"rust-ai/codex-chat-message/v1");
    digest.update((run.as_str().len() as u64).to_le_bytes());
    digest.update(run.as_str().as_bytes());
    digest.update((index as u64).to_le_bytes());
    MessageId::parse(&format!("codex-{:x}", digest.finalize()))
        .map_err(|_| Error::PublicationContract)
}
fn terminal(outcome: codex::Outcome) -> Result<RunState, Error> {
    match outcome {
        codex::Outcome::Completed => Ok(RunState::Completed),
        codex::Outcome::Interrupted => Ok(RunState::Cancelled),
        codex::Outcome::Failed => Ok(RunState::Failed),
        codex::Outcome::Unknown => Err(Error::Review),
    }
}

/// The actual F01 storage Instance must stay exclusively borrowed until
/// the turn and final event publication finish. UID is from authenticated
/// local OS identity, never an input from the UI/model. Host, registry and
/// observer remain mandatory independent services; none are mocked here.
pub async fn execute<B, A, S, H, O, P, R>(
    db: &mut Instance, principal: ProviderPrincipal<'_>, session: &SessionId, registry: &mut Registry<P,R>,
    service: Arc<Mutex<host::Service<B>>>, intent: codex_runner::Intent,
    pool: &mut Pool, book: &mut Book, journal: &mut Journal, store: &mut S,
    authority: &mut A, driver: &mut H, startup_decoder: &mut startup::Decoder,
    decoder: &mut wire_v2::Decoder, observer: &mut O, clock: &impl host::Clock,
) -> Result<codex_runner::Completed, Error>
where B: OsStore, A: admission::Authority + journal_host::Authority + retirement::RetainedExitAuthority,
    S: AnchorStore, H: turn_driver::Host, O: codex_runner::Observer,
    P: Protection, R: AnchorStore,
{
    let selection = &intent.request.selection;
    let owner = selection.scope.owner.clone();
    let run = selection.run.clone();
    let conversation = selection.scope.conversation.clone();
    // This route is specifically the authorized local chat, not a remote
    // metadata-only native dispatch. No implicit transcript import.
    if !intent.request.capture_response { return Err(Error::Review); }
    if !db.provider_run_ready_for(principal, &owner, &run, session, &selection.scope.conversation).await? {
        return Err(Error::Review);
    }
    let linked = db.provider_run_session(principal, &owner, &run).await?.ok_or(Error::Review)?;
    let project_matches = match (&linked.project, &selection.scope.project) {
        (None, None) => true,
        (Some(p), Some(id)) => &p.project == id && p.workspace == selection.scope.workspace,
        _ => false,
    };
    if linked.session != *session || linked.conversation != selection.scope.conversation
        || !project_matches || selection.snapshot.key.owner != owner {
        return Err(Error::Review);
    }
    let mut records = db.events_after(&owner, &run, 0, 2).await?;
    if records.len() != 1 { return Err(Error::Review); }
    let queued = records.pop().ok_or(Error::Review)?.event;
    if queued.sequence() != 1 || queued.state() != RunState::Queued {
        return Err(Error::Review);
    }
    // Capture the exact post-queue prefix and correlate it with the
    // bytes actually about to be sent. This snapshot is reused at final
    // publication, rather than trusting a fresh changed transcript.
    let prefix=db.provider_queued_transcript(principal,&owner,&run,session,&conversation,&intent.text)
        .await?.ok_or(Error::Review)?;
    let prompt=wire_v2::history::message_fingerprint(false,&intent.text).map_err(|_|Error::Review)?;
    let (last,prior)=prefix.fingerprints.split_last().ok_or(Error::Review)?;
    if *last!=prompt{return Err(Error::Review);}
    if matches!(intent.request.segment.thread.origin(),ai_provider_gateway::ThreadOrigin::New){
        if intent.request.existing_link.is_none()&&!prior.is_empty(){return Err(Error::Review);}
        if let Some(expected)=driver.prior_transcript(){
            if expected!=prior{return Err(Error::Review);}
        }
    }
    let account=selection.snapshot.key.clone();
    let thread=intent.request.segment.thread.id().clone();
    let ordinary=matches!(intent.request.segment.thread.origin(),ai_provider_gateway::ThreadOrigin::New);
    let now = clock.now_ms().map_err(Error::Clock)?;
    registry.review_selection(journal, store, selection, now).map_err(Error::Registry)?;
    let preparing = next_event(&queued, RunState::Preparing, now)?;
    db.append_event(&preparing).await?;

    // No synthetic terminal event on an ambiguous provider/cleanup error.
    // The Preparing record remains recoverable and is not replayed.
    let completed = codex_runner::execute(service, registry, intent, pool, book, journal,
        store, authority, driver, startup_decoder, decoder, observer, clock)
        .await.map_err(Error::Driver)?;
    let state = terminal(completed.report.outcome).map_err(|_| Error::PublicationContract)?;
    let now = clock.now_ms().map_err(Error::PublicationClock)?;
    let event = next_event(&preparing, state, now).map_err(|_| Error::PublicationContract)?;
    let messages = completed.report.responses.iter().enumerate()
        .map(|(index, text)| Ok(ImportMessage {
            id: message_id(&run, index)?, role: MessageRole::Assistant,
            body: text.clone(), created_ms: now,
        }))
        .collect::<Result<Vec<_>, Error>>()?;
    // The existing journal checkpoint was published before the broker
    // receipt. Reconstruct the intended transcript independently from F01
    // and captured messages; do not commit a mismatched checkpoint.
    if ordinary{
        let anchor=journal.require_published(store).map_err(|_|Error::PublicationContract)?;
        let saved=journal.checkpoint_view(anchor,&account,&thread).map_err(|_|Error::PublicationContract)?
            .ok_or(Error::PublicationContract)?;
        if saved.last_run!=run{return Err(Error::PublicationContract);}
        if journal.projected_resume(anchor,&completed.report.segment).map_err(|_|Error::PublicationContract)?.is_some()
            &&saved.local_transcript.is_none(){return Err(Error::PublicationContract);}
        if let Some(expected)=saved.local_transcript{
            let mut fingerprints=prefix.fingerprints.clone();
            for message in &messages{
                fingerprints.push(wire_v2::history::message_fingerprint(true,&message.body)
                    .map_err(|_|Error::PublicationContract)?);
            }
            if wire_v2::history::transcript_commitment(&fingerprints)!=expected{
                return Err(Error::PublicationContract);
            }
        }
    }
    db.complete_provider_run_checked(principal,session,&conversation,&event,&messages,&prefix)
        .await.map_err(Error::Publication)?;
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn message_ids_are_stable_across_publication_attempts_and_separate_items() {
        let run = RunId::parse("one").unwrap_or_else(|_| unreachable!());
        let other = RunId::parse("two").unwrap_or_else(|_| unreachable!());
        assert_eq!(message_id(&run, 0).ok(), message_id(&run, 0).ok());
        assert_ne!(message_id(&run, 0).ok(), message_id(&run, 1).ok());
        assert_ne!(message_id(&run, 0).ok(), message_id(&other, 0).ok());
    }
    #[test]
    fn ambiguous_provider_outcome_is_not_a_terminal_event() {
        assert!(terminal(codex::Outcome::Unknown).is_err());
        assert_eq!(terminal(codex::Outcome::Completed).ok(), Some(RunState::Completed));
        assert_eq!(terminal(codex::Outcome::Interrupted).ok(), Some(RunState::Cancelled));
    }
}
