//! Bounded, read-only fan-in for a sealed DAG. Results are untrusted data.
//! No context injection, authorization, synthesis or worker execution.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::delegation_workflow::{DelegatedQuestionInput, QuestionInputRef, question_inputs_on};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    DelegatedResultContent, DelegationFence, Instance, PreferenceScope, Result, StoreError,
};
use ai_domain::{RunId, SessionId};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

const MAX_SOURCES: u32 = 128;
const MAX_SOURCE_BYTES: u64 = 65536;
const MAX_BUNDLE_BYTES: u64 = MAX_SOURCES as u64 * MAX_SOURCE_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanInLimits {
    pub max_sources: u32,
    pub max_bytes: u64,
    /// Sum of reported worker usage, NOT token count of a rendered prompt.
    pub max_reported_tokens: u64,
}
pub struct DependencyBundle {
    pub target: String,
    pub total_bytes: u64,
    pub reported_tokens: u64,
    pub results: Vec<DelegatedResultContent>,
    /// Independently bounded reviewed question/answer data, not prompt tokens.
    pub questions: Vec<DelegatedQuestionInput>,
    /// Deterministic identity of exact scope, fence and ordered source metadata.
    pub digest: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    task: String,
    hash: [u8; 32],
    model: [u8; 32],
    tokens: u64,
    bytes: u64,
}
async fn snapshot_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    session: &SessionId,
    run: &RunId,
    target: &str,
    f: &DelegationFence,
    now: u64,
    limits: FanInLimits,
    state: &str,
) -> Result<(String, Vec<Source>, Vec<QuestionInputRef>)> {
    let scope = PreferenceScope::Session(session.clone());
    let owner = owner(tx, uid, &scope).await?;
    if current_workspace_snapshot_on(tx, &owner, &scope)
        .await?
        .as_ref()
        != Some(&f.workspace)
    {
        return Err(StoreError::DelegationTransition);
    }
    let at = int(now)?;
    let available:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegation_budget b JOIN delegated_task t USING(owner_id,run_id) JOIN delegated_task_seal z USING(owner_id,run_id,task_id) JOIN delegated_task_status s USING(owner_id,run_id,task_id) JOIN run r USING(owner_id,run_id) WHERE b.owner_id=? AND b.session_id=? AND b.run_id=? AND t.task_id=? AND b.workspace_id=? AND b.revision_id=? AND b.policy_hash=? AND t.spec_hash=? AND t.model_selector_hash=? AND t.grants_hash=? AND t.access='read_only' AND s.state=?12 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND r.last_ms<=?11 AND z.sealed_ms<=?11 AND b.deadline_ms>?11 AND t.deadline_ms>?11)")
        .bind(&owner).bind(session.as_str()).bind(run.as_str()).bind(target).bind(&f.workspace.workspace_id).bind(&f.workspace.head.id).bind(f.policy_hash.as_slice()).bind(f.spec_hash.as_slice()).bind(f.model_selector_hash.as_slice()).bind(f.grants_hash.as_slice()).bind(at).bind(state).fetch_one(&mut **tx).await?;
    if available != 1 {
        return Err(StoreError::DelegationTransition);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delegated_dependency WHERE owner_id=? AND run_id=? AND task_id=?",
    )
    .bind(&owner)
    .bind(run.as_str())
    .bind(target)
    .fetch_one(&mut **tx)
    .await?;
    if count > i64::from(limits.max_sources) {
        return Err(StoreError::DelegationTransition);
    }
    // Inner joins deliberately exclude legacy, pending, rejected, missing,
    // patch-bearing or unreviewed sources. Count equality is mandatory.
    let rows:Vec<(String,Vec<u8>,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT t.task_id,x.result_hash,x.model_hash,x.tokens,b.bytes FROM delegated_dependency d JOIN delegated_task t ON t.owner_id=d.owner_id AND t.run_id=d.run_id AND t.task_id=d.depends_on JOIN delegated_task_status s ON s.owner_id=t.owner_id AND s.run_id=t.run_id AND s.task_id=t.task_id JOIN delegated_result x ON x.owner_id=t.owner_id AND x.run_id=t.run_id AND x.task_id=t.task_id JOIN delegated_placement p ON p.owner_id=t.owner_id AND p.run_id=t.run_id AND p.task_id=t.task_id JOIN cas_ref c ON c.owner_id=x.owner_id AND c.scope_kind=3 AND c.scope_id=x.session_id AND c.namespace='artifact' AND c.object_id=x.result_ref AND c.blob_hash=x.result_hash JOIN cas_blob b ON b.hash=c.blob_hash WHERE d.owner_id=?1 AND d.run_id=?2 AND d.task_id=?3 AND x.session_id=?4 AND s.state='accepted' AND x.patch_hash IS NULL AND x.model_hash=p.model_hash AND c.deleted_ms IS NULL AND x.recorded_ms<=?5 AND EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=t.owner_id AND e.run_id=t.run_id AND e.task_id=t.task_id AND e.state='accepted' AND e.recorded_ms<=?5 AND e.evidence_hash IS NOT NULL) ORDER BY t.ordinal LIMIT ?6")
        .bind(&owner).bind(run.as_str()).bind(target).bind(session.as_str()).bind(at).bind(i64::from(limits.max_sources)).fetch_all(&mut **tx).await?;
    if rows.len() as i64 != count {
        return Err(StoreError::DelegationTransition);
    }
    let mut bytes = 0u64;
    let mut tokens = 0u64;
    let mut sources = Vec::with_capacity(rows.len());
    for (task, hash, model, t, size) in rows {
        let size = uint(size)?;
        let t = uint(t)?;
        bytes = bytes.checked_add(size).ok_or(StoreError::IntegerRange)?;
        tokens = tokens.checked_add(t).ok_or(StoreError::IntegerRange)?;
        if size == 0
            || size > MAX_SOURCE_BYTES
            || bytes > limits.max_bytes
            || tokens > limits.max_reported_tokens
        {
            return Err(StoreError::DelegationTransition);
        }
        sources.push(Source {
            task,
            hash: decode_hash(hash)?,
            model: decode_hash(model)?,
            tokens: t,
            bytes: size,
        });
    }
    let questions = question_inputs_on(tx, &owner, session, run, target, now).await?;
    Ok((owner, sources, questions))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct InputSummary {
    pub digest: [u8; 32],
    pub count: u64,
    pub bytes: u64,
    pub tokens: u64,
}
fn summarize(
    owner: &str,
    session: &SessionId,
    run: &RunId,
    target: &str,
    f: &DelegationFence,
    sources: &[Source],
    questions: &[QuestionInputRef],
) -> Result<InputSummary> {
    fn field(h: &mut Sha256, s: &str) {
        h.update((s.len() as u64).to_be_bytes());
        h.update(s.as_bytes());
    }
    let mut h = Sha256::new();
    h.update(if questions.is_empty() {
        b"rust-ai/delegated-inputs/v1"
    } else {
        b"rust-ai/delegated-inputs/v2"
    });
    for s in [
        owner,
        session.as_str(),
        run.as_str(),
        target,
        f.workspace.workspace_id.as_str(),
        f.workspace.head.id.as_str(),
    ] {
        field(&mut h, s);
    }
    h.update(f.workspace.head.epoch.to_be_bytes());
    h.update(f.workspace.head.sequence.to_be_bytes());
    for x in [
        f.workspace.manifest_hash,
        f.policy_hash,
        f.spec_hash,
        f.model_selector_hash,
        f.grants_hash,
    ] {
        h.update(x);
    }
    h.update((sources.len() as u64).to_be_bytes());
    let mut bytes = 0u64;
    let mut tokens = 0u64;
    for s in sources {
        field(&mut h, &s.task);
        h.update(s.hash);
        h.update(s.model);
        h.update(s.bytes.to_be_bytes());
        h.update(s.tokens.to_be_bytes());
        bytes = bytes.checked_add(s.bytes).ok_or(StoreError::IntegerRange)?;
        tokens = tokens
            .checked_add(s.tokens)
            .ok_or(StoreError::IntegerRange)?;
    }
    if !questions.is_empty() {
        h.update((questions.len() as u64).to_be_bytes());
        for q in questions {
            field(&mut h, &q.id);
            h.update(q.version.to_be_bytes());
            field(&mut h, &q.spec_ref);
            h.update(q.spec_hash);
            field(&mut h, &q.answer_ref);
            h.update(q.answer_hash);
            h.update(q.evidence);
            h.update(q.spec_bytes.to_be_bytes());
            h.update(q.answer_bytes.to_be_bytes());
        }
    }
    Ok(InputSummary {
        digest: h.finalize().into(),
        count: sources.len() as u64,
        bytes,
        tokens,
    })
}
pub(super) async fn input_summary_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    session: &SessionId,
    run: &RunId,
    target: &str,
    f: &DelegationFence,
    now: u64,
    limits: FanInLimits,
    state: &str,
) -> Result<InputSummary> {
    let (owner, sources, questions) =
        snapshot_on(tx, uid, session, run, target, f, now, limits, state).await?;
    summarize(&owner, session, run, target, f, &sources, &questions)
}

impl Instance {
    /// Resolve exactly the target's direct dependencies, in DAG ordinal
    /// order, and return no partial bundle if any source fails verification.
    /// Empty dependencies yield an empty bundle. Only queued read-only
    /// targets with a current fence are supported; no reservation is made.
    pub async fn collect_agent_dependencies(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        target: &str,
        f: &DelegationFence,
        now: u64,
        limits: FanInLimits,
    ) -> Result<DependencyBundle> {
        self.collect_agent_dependencies_state(uid, session, run, target, f, now, limits, "queued")
            .await
    }
    pub(super) async fn collect_agent_dependencies_state(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        target: &str,
        f: &DelegationFence,
        now: u64,
        limits: FanInLimits,
        state: &str,
    ) -> Result<DependencyBundle> {
        if !matches!(state, "queued" | "reserved" | "running")
            || !valid_id(target)
            || [
                &f.policy_hash,
                &f.spec_hash,
                &f.model_selector_hash,
                &f.grants_hash,
            ]
            .iter()
            .any(|h| !valid_hash(h))
            || !(1..=MAX_SOURCES).contains(&limits.max_sources)
            || !(1..=MAX_BUNDLE_BYTES).contains(&limits.max_bytes)
        {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let (owner, sources, question_refs) =
            snapshot_on(&mut tx, uid, session, run, target, f, now, limits, state).await?;
        tx.commit().await?;
        let mut results = Vec::with_capacity(sources.len());
        let mut total_bytes = 0u64;
        let mut reported_tokens = 0u64;
        for s in &sources {
            let result = self
                .read_agent_result(uid, session, run, &s.task, s.hash, true, s.bytes)
                .await?;
            if result.model_hash != s.model
                || result.tokens != s.tokens
                || result.text().len() as u64 != s.bytes
            {
                return Err(StoreError::DelegationTransition);
            }
            total_bytes = total_bytes
                .checked_add(s.bytes)
                .ok_or(StoreError::IntegerRange)?;
            reported_tokens = reported_tokens
                .checked_add(s.tokens)
                .ok_or(StoreError::IntegerRange)?;
            results.push(result);
        }
        let questions = self
            .read_delegated_question_inputs(uid, session, &question_refs)
            .await?;
        let mut tx = self.pool.begin().await?;
        let current =
            snapshot_on(&mut tx, uid, session, run, target, f, now, limits, state).await?;
        let digest = summarize(&owner, session, run, target, f, &sources, &question_refs)?.digest;
        if current != (owner, sources, question_refs) {
            return Err(StoreError::DelegationTransition);
        }
        tx.commit().await?;
        Ok(DependencyBundle {
            target: target.into(),
            total_bytes,
            reported_tokens,
            results,
            questions,
            digest,
        })
    }
}

pub(super) async fn receipt_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    run: &RunId,
    task: &str,
) -> Result<(InputSummary, FanInLimits)> {
    let (hash,count,bytes,tokens,max_sources,max_bytes,max_tokens):(Vec<u8>,i64,i64,i64,i64,i64,i64)=sqlx::query_as("SELECT input_hash,source_count,total_bytes,reported_tokens,max_sources,max_bytes,max_reported_tokens FROM delegated_input_receipt WHERE owner_id=? AND run_id=? AND task_id=?")
        .bind(owner).bind(run.as_str()).bind(task).fetch_optional(&mut **tx).await?.ok_or(StoreError::DelegationTransition)?;
    Ok((
        InputSummary {
            digest: decode_hash(hash)?,
            count: uint(count)?,
            bytes: uint(bytes)?,
            tokens: uint(tokens)?,
        },
        FanInLimits {
            max_sources: u32::try_from(max_sources).map_err(|_| StoreError::Integrity)?,
            max_bytes: uint(max_bytes)?,
            max_reported_tokens: uint(max_tokens)?,
        },
    ))
}
impl Instance {
    /// Re-read all physical inputs before a lifecycle transition. No legacy
    /// receipt is fabricated, and no cached plaintext is returned to a runner.
    pub(super) async fn verify_reserved_inputs(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        f: &DelegationFence,
        now: u64,
        state: &str,
    ) -> Result<(InputSummary, FanInLimits)> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let (expected, limits) = receipt_on(&mut tx, &owner, run, task).await?;
        tx.commit().await?;
        let actual = self
            .collect_agent_dependencies_state(uid, session, run, task, f, now, limits, state)
            .await?;
        if expected.digest != actual.digest
            || expected.count != actual.results.len() as u64
            || expected.bytes != actual.total_bytes
            || expected.tokens != actual.reported_tokens
        {
            return Err(StoreError::DelegationTransition);
        }
        Ok((expected, limits))
    }
}
