use crate::{Instance, Result, StoreError};
use ai_domain::{
    CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, SessionId, Version,
};

const RECOVERY_FLOOR_SQL: &str = "SELECT max(t) FROM (SELECT max(last_ms) AS t FROM run UNION ALL SELECT max(updated_ms) FROM maintenance_job)";

fn integer(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| StoreError::IntegerRange)
}
fn unsigned(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| StoreError::Integrity)
}
fn state_name(value: RunState) -> &'static str {
    match value {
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
fn parse_state(value: &str) -> Result<RunState> {
    match value {
        "queued" => Ok(RunState::Queued),
        "preparing" => Ok(RunState::Preparing),
        "model" => Ok(RunState::Model),
        "tool_request" => Ok(RunState::ToolRequest),
        "approval" => Ok(RunState::Approval),
        "running_tool" => Ok(RunState::RunningTool),
        "completed" => Ok(RunState::Completed),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        "interrupted" => Ok(RunState::Interrupted),
        _ => Err(StoreError::Integrity),
    }
}
fn origin_name(value: Origin) -> &'static str {
    match value {
        Origin::Local => "local",
        Origin::RemoteNode => "remote_node",
        Origin::ExternalProvider => "external_provider",
    }
}
fn parse_origin(value: &str) -> Result<Origin> {
    match value {
        "local" => Ok(Origin::Local),
        "remote_node" => Ok(Origin::RemoteNode),
        "external_provider" => Ok(Origin::ExternalProvider),
        _ => Err(StoreError::Integrity),
    }
}
fn terminal(value: RunState) -> bool {
    matches!(
        value,
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Interrupted
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    pub event: RunEvent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryReport {
    pub interrupted: u64,
    pub unknown_maintenance_jobs: u64,
}

/// Startup recovery may succeed without a trustworthy UTC observation.
/// A blocked clock prohibits readiness/dispatch, not classification of old claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardedRecovery {
    pub report: RecoveryReport,
    pub clock_blocked: bool,
}

/// Non-cloneable local writer for a durably admitted run. Borrows the
/// exclusive instance mutably, so recovery cannot run while the writer lives.
/// No authorization for remote execution is implied. Dropping it does not
/// retry, complete or cancel the run; startup recovery handles uncertainty.
#[must_use]
pub struct RunWriter<'a> {
    instance: &'a mut Instance,
    owner: OwnerId,
    run: RunId,
    correlation: CorrelationId,
    created_ms: u64,
    sequence: u64,
    state: RunState,
    last_ms: u64,
    guarded: bool,
    blocked: bool,
}

impl RunWriter<'_> {
    pub fn state(&self) -> RunState {
        self.state
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    /// The caller supplies only observation metadata, never a new identity or
    /// sequence. Failure is fail closed: do not infer that an external effect
    /// failed, and do not replay it. Interrupted is reserved for recovery.
    pub async fn record(
        &mut self,
        timestamp_ms: u64,
        origin: Origin,
        state: RunState,
    ) -> Result<()> {
        if self.guarded || self.blocked {
            return Err(StoreError::MaintenanceClock);
        }
        self.record_inner(|| Ok(timestamp_ms), origin, state).await
    }

    /// For an admitted live producer, obtain a fresh local UTC observation
    /// inside the transaction. A failed or cancelled write seals the writer;
    /// recovery must classify the run instead of replaying an uncertain effect.
    /// Origin is metadata, not authentication or a provider clock.
    pub async fn record_guarded(
        &mut self,
        sample: impl FnOnce() -> Result<u64>,
        origin: Origin,
        state: RunState,
    ) -> Result<()> {
        if !self.guarded || self.blocked {
            return Err(StoreError::MaintenanceClock);
        }
        self.blocked = true;
        self.record_inner(sample, origin, state).await?;
        self.blocked = false;
        Ok(())
    }

    async fn record_inner(
        &mut self,
        sample: impl FnOnce() -> Result<u64>,
        origin: Origin,
        state: RunState,
    ) -> Result<()> {
        if terminal(self.state) || matches!(state, RunState::Queued | RunState::Interrupted) {
            return Err(StoreError::InvalidEvent);
        }
        let mut tx = self.instance.pool.begin().await?;
        let timestamp_ms = if self.guarded {
            guarded_clock_in_tx(&mut tx, sample).await?
        } else {
            sample()?
        };
        if timestamp_ms < self.last_ms {
            return Err(StoreError::InvalidEvent);
        }
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(StoreError::IntegerRange)?;
        let event = RunEvent::new(RunEventInput {
            run: self.run.clone(),
            owner: self.owner.clone(),
            correlation: self.correlation.clone(),
            version: Version::V1,
            sequence,
            created_ms: self.created_ms,
            timestamp_ms,
            origin,
            state,
        })
        .map_err(|_| StoreError::InvalidEvent)?;
        Instance::append_event_in_transaction(
            &mut tx,
            &event,
            None,
            Some((self.sequence, self.state)),
        )
        .await?;
        tx.commit().await?;
        self.sequence = sequence;
        self.state = state;
        self.last_ms = timestamp_ms;
        Ok(())
    }
}

/// Sample after reading both durable projections in the same transaction
/// that will mutate a live run or a fixed maintenance job.
pub(crate) async fn guarded_clock_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    sample: impl FnOnce() -> Result<u64>,
) -> Result<u64> {
    let floor: Option<i64> = sqlx::query_scalar(RECOVERY_FLOOR_SQL)
        .fetch_one(&mut **tx)
        .await?;
    let now = sample()?;
    if floor.is_some_and(|floor| floor < 0) {
        return Err(StoreError::Integrity);
    }
    let signed = integer(now)?;
    if floor.is_some_and(|floor| floor > signed) {
        return Err(StoreError::MaintenanceClock);
    }
    Ok(now)
}

/// Shared preflight for recovery transactions, including post-reap recovery.
/// An invalid active-run journal must not be bypassed by a fallback path.
pub(crate) async fn validate_recovery_preflight(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
) -> Result<()> {
    let bad: i64 = sqlx::query_scalar(include_str!("../queries/recovery_preflight.sql"))
        .fetch_one(&mut **tx)
        .await?;
    if bad != 0 {
        return Err(StoreError::Integrity);
    }
    let bad: i64 = sqlx::query_scalar(include_str!("../queries/run_session_integrity.sql"))
        .fetch_one(&mut **tx)
        .await?;
    if bad != 0 {
        return Err(StoreError::Integrity);
    }
    Ok(())
}

impl Instance {
    /// Commit metadata and projection together. This is not the F06 state machine:
    /// only storage invariants are enforced here. Interrupted is recovery-only.
    pub async fn append_event(&self, event: &RunEvent) -> Result<()> {
        self.append_event_inner(event, None).await
    }
    /// Admit a previously queued run exactly once, recording Preparing
    /// before returning a writer. The caller must independently obtain all
    /// permissions before starting effects. This does not resume a live or
    /// interrupted run; queued is the sole admissible predecessor.
    pub async fn admit_run_writer(
        &mut self,
        owner: &OwnerId,
        run: &RunId,
        timestamp_ms: u64,
    ) -> Result<RunWriter<'_>> {
        self.admit_run_writer_inner(owner, run, || Ok(timestamp_ms), false)
            .await
    }

    /// Live admission for trusted host producers. The caller supplies its
    /// local guarded clock, not a remote provider timestamp or permission.
    /// A rejected clock leaves the queued event untouched.
    pub async fn admit_run_writer_guarded(
        &mut self,
        owner: &OwnerId,
        run: &RunId,
        sample: impl FnOnce() -> Result<u64>,
    ) -> Result<RunWriter<'_>> {
        self.admit_run_writer_inner(owner, run, sample, true).await
    }

    async fn admit_run_writer_inner(
        &mut self,
        owner: &OwnerId,
        run: &RunId,
        sample: impl FnOnce() -> Result<u64>,
        guarded: bool,
    ) -> Result<RunWriter<'_>> {
        let mut tx = self.pool.begin().await?;
        let row: Option<(String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT correlation_id,created_ms,last_seq,last_ms,state FROM run WHERE owner_id=? AND run_id=?")
            .bind(owner.as_str()).bind(run.as_str()).fetch_optional(&mut *tx).await?;
        let (correlation, created, sequence, last, state) = row.ok_or(StoreError::InvalidEvent)?;
        if state != "queued" || sequence != 1 {
            return Err(StoreError::InvalidEvent);
        }
        let timestamp_ms = if guarded {
            guarded_clock_in_tx(&mut tx, sample).await?
        } else {
            sample()?
        };
        if timestamp_ms < unsigned(last)? {
            return Err(StoreError::InvalidEvent);
        }
        let correlation = CorrelationId::parse(&correlation).map_err(|_| StoreError::Integrity)?;
        let created_ms = unsigned(created)?;
        let event = RunEvent::new(RunEventInput {
            run: run.clone(),
            owner: owner.clone(),
            correlation: correlation.clone(),
            version: Version::V1,
            sequence: 2,
            created_ms,
            timestamp_ms,
            origin: Origin::Local,
            state: RunState::Preparing,
        })
        .map_err(|_| StoreError::InvalidEvent)?;
        Self::append_event_in_transaction(&mut tx, &event, None, Some((1, RunState::Queued)))
            .await?;
        tx.commit().await?;
        Ok(RunWriter {
            instance: self,
            owner: owner.clone(),
            run: run.clone(),
            correlation,
            created_ms,
            sequence: 2,
            state: RunState::Preparing,
            last_ms: timestamp_ms,
            guarded,
            blocked: false,
        })
    }

    /// Existing-run completion/update only. A stale worker must not recreate
    /// a deleted or unknown run, nor update a run after recovery. The expected
    /// predecessor is checked inside the same transaction as the append.
    /// This is a local metadata fence, not authority to execute external effects.
    pub async fn append_event_if_current(
        &self,
        event: &RunEvent,
        expected_sequence: u64,
        expected_state: RunState,
    ) -> Result<()> {
        if expected_sequence == 0
            || expected_sequence.checked_add(1) != Some(event.sequence())
            || terminal(expected_state)
        {
            return Err(StoreError::InvalidEvent);
        }
        self.append_event_with_fence(event, None, Some((expected_sequence, expected_state)))
            .await
    }

    /// Admit the first canonical Codex model run in one transaction on the
    /// existing instance lease. This records local preparation, not a
    /// native call or proof of a provider response. A competing run, old
    /// account epoch, expired capability or stale scope refuses the entire
    /// write; there is no replay of a committed run.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_first_codex_model_run(
        &self,uid:u32,scope:&crate::BrowserSessionScope,run:&RunId,correlation:&CorrelationId,
        account:&crate::ProviderAccountKey,revision:u64,capability_hash:[u8;32],expires_ms:u64,
        clock:impl FnMut()->Result<u64>,
    )->Result<()>{
        self.create_codex_model_run(uid,scope,run,correlation,account,revision,capability_hash,expires_ms,None,clock).await
    }
    /// A successor must use the exact immutable native session binding
    /// and the latest completed model run. No parallel live run, migration,
    /// automatic retry or reuse of a previous run identifier.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_successor_codex_model_run(
        &self,uid:u32,scope:&crate::BrowserSessionScope,previous:&RunId,native:&str,
        run:&RunId,correlation:&CorrelationId,account:&crate::ProviderAccountKey,
        revision:u64,capability_hash:[u8;32],expires_ms:u64,clock:impl FnMut()->Result<u64>,
    )->Result<()>{
        if previous==run||native.is_empty(){return Err(StoreError::ProviderTransition);}
        self.create_codex_model_run(uid,scope,run,correlation,account,revision,capability_hash,
            expires_ms,Some((previous,native,None)),clock).await
    }
    /// Reuse the normal transactional successor admission after an exact
    /// completed maintenance receipt. A caller must independently verify
    /// the retained or restored physical checkpoint and segment generation.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_post_compaction_codex_model_run(
        &self,uid:u32,scope:&crate::BrowserSessionScope,previous:&RunId,native:&str,
        checkpoint:[u8;32],generation:u64,run:&RunId,correlation:&CorrelationId,
        account:&crate::ProviderAccountKey,revision:u64,capability_hash:[u8;32],
        expires_ms:u64,clock:impl FnMut()->Result<u64>,
    )->Result<()>{
        if previous==run||native.is_empty()||checkpoint==[0;32]||generation==0{
            return Err(StoreError::ProviderTransition);
        }
        self.create_codex_model_run(uid,scope,run,correlation,account,revision,capability_hash,
            expires_ms,Some((previous,native,Some((checkpoint,generation)))),clock).await
    }
    #[allow(clippy::too_many_arguments)]
    async fn create_codex_model_run(
        &self,uid:u32,scope:&crate::BrowserSessionScope,run:&RunId,correlation:&CorrelationId,
        account:&crate::ProviderAccountKey,revision:u64,capability_hash:[u8;32],expires_ms:u64,
        successor:Option<(&RunId,&str,Option<([u8;32],u64)>)>,mut clock:impl FnMut()->Result<u64>,
    )->Result<()>{
        if account.epoch!=1||revision==0||capability_hash==[0;32]{return Err(StoreError::ProviderTransition);}
        let mut tx=self.pool.begin().await?;
        let row:Option<(String,String,String,String)>=sqlx::query_as(include_str!("../queries/browser_session_scope.sql"))
            .bind(i64::from(uid)).bind(scope.session.as_str()).fetch_optional(&mut *tx).await?;
        let Some((owner,chat,workspace,project))=row else{return Err(StoreError::InvalidScope);};
        if owner!=scope.owner.as_str()||chat!=scope.conversation.as_str()||workspace!=scope.workspace.as_str()||project!=scope.project.as_str(){
            return Err(StoreError::InvalidScope);
        }
        let now=guarded_clock_in_tx(&mut tx,&mut clock).await?;
        if now>=expires_ms{return Err(StoreError::ProviderTransition);}
        let slot:i64=if let Some((previous,native,compaction))=successor{
            let checkpoint=compaction.as_ref().map(|(hash,_)|hash.as_slice());
            let generation=compaction.map(|(_,g)|integer(g)).transpose()?;
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_session_binding p JOIN run_session b USING(owner_id,session_id) JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id WHERE p.owner_id=?1 AND p.session_id=?2 AND p.account_id=?3 AND p.epoch=?4 AND p.capability_revision=?5 AND p.thread_ref=?6 AND b.run_id=?7 AND r.state='completed' AND r.created_ms<?8 AND r.last_ms<=?8 AND ((?9 IS NULL AND ?10 IS NULL AND EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=b.owner_id AND t.session_id=b.session_id AND t.run_id=b.run_id)) OR (?9 IS NOT NULL AND ?10 IS NOT NULL AND EXISTS(SELECT 1 FROM provider_compaction_receipt c WHERE c.owner_id=b.owner_id AND c.session_id=b.session_id AND c.run_id=b.run_id AND c.terminal_seq=r.last_seq AND c.checkpoint_after=?9 AND c.runtime_generation=?10 AND c.observed_ms<=?8) AND NOT EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=b.owner_id AND t.run_id=b.run_id))) AND NOT EXISTS(SELECT 1 FROM run_session x JOIN run y USING(owner_id,run_id) WHERE x.owner_id=b.owner_id AND x.session_id=b.session_id AND x.run_id<>b.run_id AND (y.state NOT IN ('completed','failed','cancelled','interrupted') OR y.created_ms>=r.created_ms)))")
                .bind(&owner).bind(scope.session.as_str()).bind(&account.id).bind(integer(account.epoch)?)
                .bind(integer(revision)?).bind(native).bind(previous.as_str()).bind(integer(now)?)
                .bind(checkpoint).bind(generation).fetch_one(&mut *tx).await?
        }else{
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_session s WHERE s.owner_id=?1 AND s.session_id=?2 AND NOT EXISTS(SELECT 1 FROM provider_session_binding p WHERE p.owner_id=s.owner_id AND p.session_id=s.session_id) AND NOT EXISTS(SELECT 1 FROM run_session b WHERE b.owner_id=s.owner_id AND b.session_id=s.session_id))")
                .bind(&owner).bind(scope.session.as_str()).fetch_one(&mut *tx).await?
        };
        if slot!=1{return Err(StoreError::ProviderTransition);}
        let current:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch a JOIN provider_capability_revision c USING(owner_id,account_id,epoch) WHERE a.owner_id=?1 AND a.account_id=?2 AND a.epoch=?3 AND a.provider='codex' AND a.billing_kind='subscription' AND a.credential_ref LIKE 'native-%' AND a.revoked_ms IS NULL AND a.bound_ms<=?4 AND a.epoch=(SELECT max(x.epoch) FROM provider_account_epoch x WHERE x.owner_id=a.owner_id AND x.account_id=a.account_id) AND c.revision_no=?5 AND c.capability_hash=?6 AND c.observed_ms<=?4 AND c.expires_ms>?4 AND c.revision_no=(SELECT max(y.revision_no) FROM provider_capability_revision y WHERE y.owner_id=c.owner_id AND y.account_id=c.account_id AND y.epoch=c.epoch))")
            .bind(&owner).bind(&account.id).bind(integer(account.epoch)?).bind(integer(now)?)
            .bind(integer(revision)?).bind(capability_hash.as_slice()).fetch_one(&mut *tx).await?;
        if current!=1{return Err(StoreError::ProviderTransition);}
        for (sequence,state,previous) in [
            (1,RunState::Queued,None),
            (2,RunState::Preparing,Some((1,RunState::Queued))),
            (3,RunState::Model,Some((2,RunState::Preparing))),
        ]{
            let event=RunEvent::new(RunEventInput{owner:scope.owner.clone(),run:run.clone(),
                correlation:correlation.clone(),version:Version::V1,sequence,created_ms:now,timestamp_ms:now,
                origin:Origin::Local,state}).map_err(|_|StoreError::InvalidEvent)?;
            Self::append_event_in_transaction(&mut tx,&event,
                if sequence==1{Some((uid,&scope.session))}else{None},previous).await?;
        }
        let after=guarded_clock_in_tx(&mut tx,&mut clock).await?;
        if after<now||after>=expires_ms{return Err(StoreError::ProviderTransition);}
        tx.commit().await?;
        Ok(())
    }
    /// Offline trusted caller: atomically create the first queued event and bind its session.
    /// UID must be obtained by the caller, never accepted as an IPC claim.
    pub async fn append_session_start(
        &mut self,
        uid: u32,
        session: &SessionId,
        event: &RunEvent,
    ) -> Result<()> {
        if event.sequence() != 1 || event.state() != RunState::Queued {
            return Err(StoreError::InvalidEvent);
        }
        self.append_event_inner(event, Some((uid, session))).await
    }
    async fn append_event_inner(
        &self,
        event: &RunEvent,
        binding: Option<(u32, &SessionId)>,
    ) -> Result<()> {
        self.append_event_with_fence(event, binding, None).await
    }

    async fn append_event_with_fence(
        &self,
        event: &RunEvent,
        binding: Option<(u32, &SessionId)>,
        fence: Option<(u64, RunState)>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::append_event_in_transaction(&mut tx, event, binding, fence).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn append_event_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        event: &RunEvent,
        binding: Option<(u32, &SessionId)>,
        fence: Option<(u64, RunState)>,
    ) -> Result<()> {
        if event.version() != Version::V1 || event.state() == RunState::Interrupted {
            return Err(StoreError::InvalidEvent);
        }
        let seq = integer(event.sequence())?;
        let created = integer(event.created_ms())?;
        let timestamp = integer(event.timestamp_ms())?;
        let owner = event.owner().as_str();
        let run = event.run().as_str();
        let correlation = event.correlation().as_str();
        let state = state_name(event.state());
        let existing: Option<(String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT correlation_id,created_ms,last_seq,last_ms,state FROM run WHERE owner_id=? AND run_id=?")
            .bind(owner).bind(run).fetch_optional(&mut **tx).await?;
        match existing {
            None => {
                if fence.is_some() {
                    return Err(StoreError::InvalidEvent);
                }
                if seq != 1 || event.state() != RunState::Queued {
                    return Err(StoreError::InvalidEvent);
                }
                sqlx::query("INSERT INTO run(owner_id,run_id,correlation_id,created_ms,last_ms,last_seq,state) VALUES(?,?,?,?,?,?,?)")
                    .bind(owner).bind(run).bind(correlation).bind(created).bind(timestamp).bind(seq).bind(state)
                    .execute(&mut **tx).await?;
                if let Some((uid, session)) = binding {
                    let changed = sqlx::query(include_str!("../queries/bind_new_run_session.sql"))
                        .bind(i64::from(uid))
                        .bind(owner)
                        .bind(run)
                        .bind(session.as_str())
                        .execute(&mut **tx)
                        .await?
                        .rows_affected();
                    if changed != 1 {
                        return Err(StoreError::RunBinding);
                    }
                }
            }
            Some((prior_correlation, prior_created, last, last_ms, prior_state)) => {
                if let Some((expected_sequence, expected_state)) = fence {
                    if integer(expected_sequence)? != last
                        || state_name(expected_state) != prior_state
                    {
                        return Err(StoreError::InvalidEvent);
                    }
                }
                if binding.is_some()
                    || prior_correlation != correlation
                    || prior_created != created
                    || last.checked_add(1) != Some(seq)
                    || timestamp < last_ms
                    || terminal(parse_state(&prior_state)?)
                    || event.state() == RunState::Queued
                {
                    return Err(StoreError::InvalidEvent);
                }
                let update = sqlx::query("UPDATE run SET last_ms=?,last_seq=?,state=? WHERE owner_id=? AND run_id=? AND last_seq=?")
                    .bind(timestamp).bind(seq).bind(state).bind(owner).bind(run).bind(last).execute(&mut **tx).await?;
                if update.rows_affected() != 1 {
                    return Err(StoreError::InvalidEvent);
                }
            }
        }
        sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) VALUES(?,?,?,?,1,0,?,?)")
            .bind(owner).bind(run).bind(seq).bind(timestamp).bind(origin_name(event.origin())).bind(state)
            .execute(&mut **tx).await?;
        Ok(())
    }
    /// Bounded per-run replay, owner scoped. Owner ID is not a credential.
    /// The caller must be trusted until authenticated IPC is implemented.
    pub async fn events_after(
        &self,
        owner: &OwnerId,
        run: &RunId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<EventRecord>> {
        // Provisional internal safety ceiling, not a product quota.
        if limit == 0 || limit > 1024 {
            return Err(StoreError::IntegerRange);
        }
        type ReplayRow = (String, i64, i64, i64, String, String, i64, i64);
        let rows: Vec<ReplayRow> = sqlx::query_as(
            "SELECT r.correlation_id,r.created_ms,e.seq,e.timestamp_ms,e.origin,e.state,e.version_major,e.version_minor \
             FROM run_event e JOIN run r ON r.owner_id=e.owner_id AND r.run_id=e.run_id \
             WHERE e.owner_id=? AND e.run_id=? AND e.seq>? ORDER BY e.seq LIMIT ?")
            .bind(owner.as_str()).bind(run.as_str()).bind(integer(after)?).bind(i64::from(limit)).fetch_all(&self.pool).await?;
        let mut previous_seq = after;
        let mut previous_timestamp = None;
        rows.into_iter()
            .map(
                |(correlation, created, seq, timestamp, origin, state, major, minor)| {
                    let seq = unsigned(seq)?;
                    let timestamp = unsigned(timestamp)?;
                    if (major, minor) != (1, 0)
                        || previous_seq.checked_add(1) != Some(seq)
                        || previous_timestamp.is_some_and(|prior| timestamp < prior)
                    {
                        return Err(StoreError::Integrity);
                    }
                    previous_seq = seq;
                    previous_timestamp = Some(timestamp);
                    let event = RunEvent::new(RunEventInput {
                        run: run.clone(),
                        owner: owner.clone(),
                        correlation: CorrelationId::parse(&correlation)
                            .map_err(|_| StoreError::Integrity)?,
                        version: Version::V1,
                        sequence: seq,
                        created_ms: unsigned(created)?,
                        timestamp_ms: timestamp,
                        origin: parse_origin(&origin)?,
                        state: parse_state(&state)?,
                    })
                    .map_err(|_| StoreError::Integrity)?;
                    Ok(EventRecord { event })
                },
            )
            .collect()
    }
    /// Called only on startup, while holding the exclusive lease, before any work
    /// is admitted. No tool/action is replayed. Queued work is left untouched.
    pub async fn recover_interrupted(&self, now_ms: u64) -> Result<RecoveryReport> {
        Ok(self
            .recover_interrupted_inner(|| Ok(now_ms), false)
            .await?
            .report)
    }

    /// Trusted daemon startup, under the exclusive lease, before admitting any
    /// clients or workers. The caller samples its guarded UTC clock only after
    /// the preflight and durable floor have been read in the transaction.
    /// On invalid UTC, preserve each projection timestamp, classify interrupted
    /// runs and unknown fixed jobs, then require the caller to refuse readiness.
    /// Database errors are never converted to successful recovery.
    pub async fn recover_interrupted_guarded(
        &mut self,
        sample: impl FnOnce() -> Result<u64>,
    ) -> Result<GuardedRecovery> {
        self.recover_interrupted_inner(sample, true).await
    }

    /// Recheck both durable projections after recovery has committed and just
    /// before a trusted daemon admits work. Take the sample after the read.
    /// No state is mutated; this is not an authorization or dispatch grant.
    pub async fn verify_recovery_clock(&self, sample: impl FnOnce() -> Result<u64>) -> Result<()> {
        let floor: Option<i64> = sqlx::query_scalar(RECOVERY_FLOOR_SQL)
            .fetch_one(&self.pool)
            .await?;
        let now = integer(sample()?)?;
        if floor.is_some_and(|floor| floor > now) {
            return Err(StoreError::MaintenanceClock);
        }
        Ok(())
    }

    async fn recover_interrupted_inner(
        &self,
        sample: impl FnOnce() -> Result<u64>,
        guarded: bool,
    ) -> Result<GuardedRecovery> {
        let mut tx = self.pool.begin().await?;
        validate_recovery_preflight(&mut tx).await?;
        let floor: Option<i64> = if guarded {
            sqlx::query_scalar(RECOVERY_FLOOR_SQL)
                .fetch_one(&mut *tx)
                .await?
        } else {
            None
        };
        let (now, clock_blocked) = match sample().and_then(integer) {
            Ok(now) if guarded && floor.is_some_and(|floor| floor > now) => (0, true),
            Ok(now) => (now, false),
            Err(StoreError::MaintenanceClock | StoreError::IntegerRange) if guarded => (0, true),
            Err(error) => return Err(error),
        };
        // With now=0 the existing max() projections preserve each row's time.
        // The journal remains an ordering projection, not evidence of wall time.
        let insert = sqlx::query("INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) \
            SELECT owner_id,run_id,last_seq+1,max(last_ms,?),1,0,'local','interrupted' FROM run \
            WHERE state IN ('preparing','model','tool_request','approval','running_tool')")
            .bind(now).execute(&mut *tx).await?;
        let update = sqlx::query(
            "UPDATE run SET last_seq=last_seq+1,last_ms=max(last_ms,?),state='interrupted' \
            WHERE state IN ('preparing','model','tool_request','approval','running_tool')",
        )
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if insert.rows_affected() != update.rows_affected() {
            return Err(StoreError::Integrity);
        }
        let jobs = sqlx::query(include_str!("../queries/recover_check_jobs.sql"))
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(GuardedRecovery {
            report: RecoveryReport {
                interrupted: update.rows_affected(),
                unknown_maintenance_jobs: jobs.rows_affected(),
            },
            clock_blocked,
        })
    }
}
