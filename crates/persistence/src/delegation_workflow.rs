//! Local-only orchestration of queued tasks. No provider resume, process
//! suspension, permission grant, timer or resource release.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::delegation_admission::readiness_on;
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, DelegationFence, DelegationReadiness, Instance, PreferenceScope,
    QuestionDraft, Result, StoreError, WorkspaceSnapshot,
};
use ai_domain::{RunId, SessionId};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

const MAX_QUESTION_BYTES: u64 = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GateState {
    Ready,
    Waiting,
    Blocked,
}
pub(super) async fn gate_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    run: &RunId,
    task: &str,
    now: u64,
) -> Result<GateState> {
    let at = int(now)?;
    let cancelled: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM delegation_cancel WHERE owner_id=? AND run_id=?)",
    )
    .bind(owner)
    .bind(run.as_str())
    .fetch_one(&mut **tx)
    .await?;
    if cancelled != 0 {
        return Ok(GateState::Blocked);
    }
    let rows:Vec<(String,i64,i64,Option<i64>,Option<i64>)>=sqlx::query_as("SELECT gate_state,created_ms,updated_ms,expires_ms,resumed_ms FROM delegated_question_state WHERE owner_id=? AND run_id=? AND task_id=? ORDER BY question_id LIMIT 17")
        .bind(owner).bind(run.as_str()).bind(task).fetch_all(&mut **tx).await?;
    if rows.len() > 16 {
        return Err(StoreError::Integrity);
    }
    let mut waiting = false;
    let mut blocked = false;
    for (state, created, updated, expires, resumed) in rows {
        if created > at || updated > at || resumed.is_some_and(|v| v > at) {
            return Err(StoreError::DelegationTransition);
        }
        match state.as_str() {
            "ready" if resumed.is_some() => {}
            "waiting" if expires.is_some_and(|v| v <= at) => blocked = true,
            "waiting" => waiting = true,
            "blocked" => blocked = true,
            _ => return Err(StoreError::Integrity),
        }
    }
    Ok(if blocked {
        GateState::Blocked
    } else if waiting {
        GateState::Waiting
    } else {
        GateState::Ready
    })
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuestionInputRef {
    pub id: String,
    pub version: u64,
    pub spec_ref: String,
    pub spec_hash: [u8; 32],
    pub answer_ref: String,
    pub answer_hash: [u8; 32],
    pub evidence: [u8; 32],
    pub spec_bytes: u64,
    pub answer_bytes: u64,
}
/// Untrusted, local-only answer and original question bytes. No Debug/serde.
pub struct DelegatedQuestionInput {
    pub question: String,
    pub version: u64,
    pub spec_hash: [u8; 32],
    pub answer_hash: [u8; 32],
    spec: Vec<u8>,
    answer: Vec<u8>,
}
impl DelegatedQuestionInput {
    pub fn spec(&self) -> &[u8] {
        &self.spec
    }
    pub fn answer(&self) -> &[u8] {
        &self.answer
    }
}
pub(super) async fn question_inputs_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    run: &RunId,
    task: &str,
    now: u64,
) -> Result<Vec<QuestionInputRef>> {
    if gate_on(tx, owner, run, task, now).await? != GateState::Ready {
        return Err(StoreError::DelegationTransition);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delegated_question_gate WHERE owner_id=? AND run_id=? AND task_id=?",
    )
    .bind(owner)
    .bind(run.as_str())
    .bind(task)
    .fetch_one(&mut **tx)
    .await?;
    let rows:Vec<(String,i64,String,Vec<u8>,String,Vec<u8>,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT q.question_id,a.answer_version,q.spec_ref,q.spec_hash,x.answer_ref,x.answer_hash,a.evidence_hash,sb.bytes,ab.bytes FROM delegated_question_gate g JOIN question_request q USING(owner_id,question_id) JOIN delegated_question_resume a USING(owner_id,question_id) JOIN question_answer x ON x.owner_id=a.owner_id AND x.question_id=a.question_id AND x.version=a.answer_version JOIN cas_blob sb ON sb.hash=q.spec_hash JOIN cas_blob ab ON ab.hash=x.answer_hash WHERE g.owner_id=? AND g.run_id=? AND g.task_id=? AND q.session_id=? AND q.state='resumed' AND x.complete=1 AND x.answer_hash=a.answer_hash ORDER BY q.question_id LIMIT 17")
        .bind(owner).bind(run.as_str()).bind(task).bind(session.as_str()).fetch_all(&mut **tx).await?;
    if rows.len() > 16 || rows.len() as i64 != count {
        return Err(StoreError::DelegationTransition);
    }
    rows.into_iter()
        .map(|(id, v, sr, sh, ar, ah, ev, sb, ab)| {
            let sb = uint(sb)?;
            let ab = uint(ab)?;
            if sb == 0 || ab == 0 || sb > MAX_QUESTION_BYTES || ab > MAX_QUESTION_BYTES {
                return Err(StoreError::DelegationTransition);
            }
            Ok(QuestionInputRef {
                id,
                version: uint(v)?,
                spec_ref: sr,
                spec_hash: decode_hash(sh)?,
                answer_ref: ar,
                answer_hash: decode_hash(ah)?,
                evidence: decode_hash(ev)?,
                spec_bytes: sb,
                answer_bytes: ab,
            })
        })
        .collect()
}
impl Instance {
    pub(super) async fn read_delegated_question_inputs(
        &self,
        uid: u32,
        session: &SessionId,
        refs: &[QuestionInputRef],
    ) -> Result<Vec<DelegatedQuestionInput>> {
        let scope = PreferenceScope::Session(session.clone());
        let mut out = Vec::with_capacity(refs.len());
        for q in refs {
            let spec = self
                .read_cas_bytes(
                    uid,
                    &scope,
                    &CasObject {
                        namespace: CasNamespace::Artifact,
                        id: q.spec_ref.clone(),
                    },
                    q.spec_hash,
                    q.spec_bytes,
                )
                .await?;
            let answer = self
                .read_cas_bytes(
                    uid,
                    &scope,
                    &CasObject {
                        namespace: CasNamespace::Artifact,
                        id: q.answer_ref.clone(),
                    },
                    q.answer_hash,
                    q.answer_bytes,
                )
                .await?;
            if spec.len() as u64 != q.spec_bytes || answer.len() as u64 != q.answer_bytes {
                return Err(StoreError::DelegationTransition);
            }
            out.push(DelegatedQuestionInput {
                question: q.id.clone(),
                version: q.version,
                spec_hash: q.spec_hash,
                answer_hash: q.answer_hash,
                spec,
                answer,
            });
        }
        Ok(out)
    }
    /// Create a managed local question and exact gates atomically.
    pub async fn create_delegation_question(
        &mut self,
        uid: u32,
        d: &QuestionDraft,
        workspace: &WorkspaceSnapshot,
        now: u64,
    ) -> Result<()> {
        if !valid_id(&d.id)
            || !valid_id(&d.spec.id)
            || !valid_hash(&d.spec.hash)
            || d.provider_request.is_some()
            || d.workspace_revision != Some(workspace.manifest_hash)
            || d.expires_ms.is_some_and(|v| v <= now)
            || d.blockers.is_empty()
            || d.blockers.len() > 128
            || d.blockers.iter().any(|b| !valid_id(b))
            || d.blockers.iter().collect::<BTreeSet<_>>().len() != d.blockers.len()
        {
            return Err(StoreError::QuestionTransition);
        }
        let scope = PreferenceScope::Session(d.session.clone());
        let spec = self
            .read_cas_bytes(
                uid,
                &scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: d.spec.id.clone(),
                },
                d.spec.hash,
                MAX_QUESTION_BYTES,
            )
            .await?;
        if spec.is_empty() {
            return Err(StoreError::QuestionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        if current_workspace_snapshot_on(&mut tx, &owner, &scope)
            .await?
            .as_ref()
            != Some(workspace)
        {
            return Err(StoreError::QuestionTransition);
        }
        let at = int(now)?;
        sqlx::query("INSERT INTO question_request(owner_id,question_id,run_id,session_id,workspace_revision_hash,spec_ref,spec_hash,created_ms,expires_ms,updated_ms) VALUES(?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.id).bind(d.run.as_str()).bind(d.session.as_str()).bind(workspace.manifest_hash.as_slice()).bind(&d.spec.id).bind(d.spec.hash.as_slice()).bind(at).bind(d.expires_ms.map(int).transpose()?).bind(at).execute(&mut *tx).await?;
        for task in &d.blockers {
            sqlx::query("INSERT INTO question_blocker VALUES(?,?,?)")
                .bind(&owner)
                .bind(&d.id)
                .bind(task)
                .execute(&mut *tx)
                .await?;
        }
        for task in &d.blockers {
            sqlx::query("INSERT INTO delegated_question_gate VALUES(?,?,?,?)")
                .bind(&owner)
                .bind(d.run.as_str())
                .bind(task)
                .bind(&d.id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Review complete answer explicitly. Exact replay returns original
    /// receipt. This does not resume a process or validate typed semantics.
    pub async fn resume_delegation_question(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        id: &str,
        workspace: &WorkspaceSnapshot,
        version: u64,
        expected_spec: [u8; 32],
        expected_answer: [u8; 32],
        evidence: [u8; 32],
        now: u64,
    ) -> Result<u64> {
        if !valid_id(id)
            || version == 0
            || [&expected_spec, &expected_answer, &evidence]
                .iter()
                .any(|h| !valid_hash(h))
        {
            return Err(StoreError::QuestionTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &scope).await?;
        if current_workspace_snapshot_on(&mut tx, &owner_id, &scope)
            .await?
            .as_ref()
            != Some(workspace)
        {
            return Err(StoreError::QuestionTransition);
        }
        let row:Option<(String,String,Vec<u8>,String,Vec<u8>,String)>=sqlx::query_as("SELECT q.state,q.spec_ref,q.spec_hash,a.answer_ref,a.answer_hash,b.revision_id FROM question_request q JOIN question_answer a USING(owner_id,question_id) JOIN delegation_budget b ON b.owner_id=q.owner_id AND b.run_id=q.run_id AND b.session_id=q.session_id WHERE q.owner_id=? AND q.question_id=? AND q.session_id=? AND q.run_id=? AND a.version=? AND a.complete=1 AND b.workspace_id=? AND EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=q.owner_id AND g.question_id=q.question_id)")
            .bind(&owner_id).bind(id).bind(session.as_str()).bind(run.as_str()).bind(int(version)?).bind(&workspace.workspace_id).fetch_optional(&mut *tx).await?;
        let (state, sr, sh, ar, ah, revision) = row.ok_or(StoreError::QuestionTransition)?;
        if decode_hash(sh)? != expected_spec
            || decode_hash(ah)? != expected_answer
            || revision != workspace.head.id
        {
            return Err(StoreError::QuestionTransition);
        }
        if state == "resumed" {
            let old:Option<(i64,Vec<u8>,Vec<u8>,i64)>=sqlx::query_as("SELECT answer_version,answer_hash,evidence_hash,recorded_ms FROM delegated_question_resume WHERE owner_id=? AND question_id=?").bind(&owner_id).bind(id).fetch_optional(&mut *tx).await?;
            let (v, h, e, at) = old.ok_or(StoreError::QuestionTransition)?;
            if v != int(version)?
                || decode_hash(h)? != expected_answer
                || decode_hash(e)? != evidence
                || at > int(now)?
            {
                return Err(StoreError::QuestionTransition);
            }
            tx.commit().await?;
            return uint(at);
        }
        if state != "answered" {
            return Err(StoreError::QuestionTransition);
        }
        tx.commit().await?;
        for (reference, hash) in [(sr, expected_spec), (ar, expected_answer)] {
            let data = self
                .read_cas_bytes(
                    uid,
                    &scope,
                    &CasObject {
                        namespace: CasNamespace::Artifact,
                        id: reference,
                    },
                    hash,
                    MAX_QUESTION_BYTES,
                )
                .await?;
            if data.is_empty() {
                return Err(StoreError::QuestionTransition);
            }
        }
        let mut tx = self.pool.begin().await?;
        let current = owner(&mut tx, uid, &scope).await?;
        if current != owner_id
            || current_workspace_snapshot_on(&mut tx, &current, &scope)
                .await?
                .as_ref()
                != Some(workspace)
        {
            return Err(StoreError::QuestionTransition);
        }
        let at = int(now)?;
        sqlx::query("INSERT INTO delegated_question_resume VALUES(?,?,?,?,?,?)")
            .bind(&current)
            .bind(id)
            .bind(int(version)?)
            .bind(expected_answer.as_slice())
            .bind(evidence.as_slice())
            .bind(at)
            .execute(&mut *tx)
            .await?;
        let n=sqlx::query("UPDATE question_request SET state='resumed',updated_ms=? WHERE owner_id=? AND question_id=? AND state='answered'").bind(at).bind(&current).bind(id).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::QuestionTransition);
        }
        tx.commit().await?;
        Ok(now)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationCancellation {
    pub already_requested: bool,
    pub cancelled_queued: u64,
    pub requested_stop: u64,
    pub rejected_unreviewed: u64,
    pub closed_questions: u64,
    pub uncertain: u64,
}
impl Instance {
    /// Cancel the bounded DAG, not the parent run or any actual worker.
    /// Active attempts retain their resource leases; unknown is untouched.
    pub async fn cancel_delegation_run(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        expected_ordinal: u64,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<DelegationCancellation> {
        if expected_ordinal > 128 || !valid_hash(&evidence) {
            return Err(StoreError::DelegationTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM delegation_budget WHERE owner_id=? AND run_id=? AND session_id=?)").bind(&owner).bind(run.as_str()).bind(session.as_str()).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::DelegationTransition);
        }
        let at = int(now)?;
        let old:Option<(i64,Vec<u8>,i64)>=sqlx::query_as("SELECT expected_ordinal,evidence_hash,recorded_ms FROM delegation_cancel WHERE owner_id=? AND run_id=?").bind(&owner).bind(run.as_str()).fetch_optional(&mut *tx).await?;
        if let Some((ordinal, hash, recorded)) = old {
            if ordinal != int(expected_ordinal)? || decode_hash(hash)? != evidence || recorded > at
            {
                return Err(StoreError::DelegationTransition);
            }
            let uncertain:i64=sqlx::query_scalar("SELECT count(*) FROM delegated_task_status WHERE owner_id=? AND run_id=? AND state IN ('unknown','cancel_requested')").bind(&owner).bind(run.as_str()).fetch_one(&mut *tx).await?;
            tx.commit().await?;
            return Ok(DelegationCancellation {
                already_requested: true,
                cancelled_queued: 0,
                requested_stop: 0,
                rejected_unreviewed: 0,
                closed_questions: 0,
                uncertain: uint(uncertain)?,
            });
        }
        let future:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM question_request q WHERE q.owner_id=? AND q.run_id=? AND (q.updated_ms>?3 OR EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id AND a.answered_ms>?3)) AND EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=q.owner_id AND g.question_id=q.question_id))").bind(&owner).bind(run.as_str()).bind(at).fetch_one(&mut *tx).await?;
        if future != 0 {
            return Err(StoreError::DelegationTransition);
        }
        sqlx::query("INSERT INTO delegation_cancel VALUES(?,?,?,?,?)")
            .bind(&owner)
            .bind(run.as_str())
            .bind(int(expected_ordinal)?)
            .bind(evidence.as_slice())
            .bind(at)
            .execute(&mut *tx)
            .await?;
        let cancelled_queued=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms,evidence_hash) SELECT owner_id,run_id,task_id,1,'cancelled',?1,?2 FROM delegated_task_status WHERE owner_id=?3 AND run_id=?4 AND state='queued'")
            .bind(at).bind(evidence.as_slice()).bind(&owner).bind(run.as_str()).execute(&mut *tx).await?.rows_affected();
        let requested_stop=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms,evidence_hash) SELECT s.owner_id,s.run_id,s.task_id,(SELECT max(e.seq)+1 FROM delegated_event e WHERE e.owner_id=s.owner_id AND e.run_id=s.run_id AND e.task_id=s.task_id),'cancel_requested',?1,?2 FROM delegated_task_status s WHERE s.owner_id=?3 AND s.run_id=?4 AND s.state IN ('reserved','running')")
            .bind(at).bind(evidence.as_slice()).bind(&owner).bind(run.as_str()).execute(&mut *tx).await?.rows_affected();
        let rejected_unreviewed=sqlx::query("INSERT INTO delegated_event(owner_id,run_id,task_id,seq,state,recorded_ms,evidence_hash) SELECT s.owner_id,s.run_id,s.task_id,(SELECT max(e.seq)+1 FROM delegated_event e WHERE e.owner_id=s.owner_id AND e.run_id=s.run_id AND e.task_id=s.task_id),'rejected',?1,?2 FROM delegated_task_status s WHERE s.owner_id=?3 AND s.run_id=?4 AND s.state='awaiting_review'")
            .bind(at).bind(evidence.as_slice()).bind(&owner).bind(run.as_str()).execute(&mut *tx).await?.rows_affected();
        let closed_questions=sqlx::query("UPDATE question_request SET state=CASE state WHEN 'pending' THEN 'cancelled' ELSE 'failed' END,updated_ms=?1 WHERE owner_id=?2 AND run_id=?3 AND state IN ('pending','answered') AND EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=question_request.owner_id AND g.question_id=question_request.question_id)")
            .bind(at).bind(&owner).bind(run.as_str()).execute(&mut *tx).await?.rows_affected();
        let uncertain:i64=sqlx::query_scalar("SELECT count(*) FROM delegated_task_status WHERE owner_id=? AND run_id=? AND state IN ('unknown','cancel_requested')").bind(&owner).bind(run.as_str()).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(DelegationCancellation {
            already_requested: false,
            cancelled_queued,
            requested_stop,
            rejected_unreviewed,
            closed_questions,
            uncertain: uint(uncertain)?,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationPlanEntry {
    pub task: String,
    pub readiness: DelegationReadiness,
    pub queued_dependents: u64,
    pub deadline_ms: u64,
    pub ordinal: u64,
}
impl Instance {
    /// Snapshot of explicitly selected candidates in a single run. Ready
    /// first, then number of directly blocked successors, deadline, ordinal.
    pub async fn plan_delegation_candidates(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        candidates: &[(String, DelegationFence)],
        now: u64,
    ) -> Result<Vec<DelegationPlanEntry>> {
        if candidates.is_empty()
            || candidates.len() > 128
            || candidates
                .iter()
                .map(|(id, _)| id)
                .collect::<BTreeSet<_>>()
                .len()
                != candidates.len()
        {
            return Err(StoreError::DelegationTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let mut out = Vec::with_capacity(candidates.len());
        for (task, f) in candidates {
            let readiness = readiness_on(&mut tx, &owner, session, run, task, f, now).await?;
            let (ordinal,deadline,dependents):(i64,i64,i64)=sqlx::query_as("SELECT t.ordinal,t.deadline_ms,(SELECT count(*) FROM delegated_dependency d JOIN delegated_task_status s ON s.owner_id=d.owner_id AND s.run_id=d.run_id AND s.task_id=d.task_id WHERE d.owner_id=t.owner_id AND d.run_id=t.run_id AND d.depends_on=t.task_id AND s.state='queued') FROM delegated_task t WHERE t.owner_id=? AND t.run_id=? AND t.task_id=?")
                .bind(&owner).bind(run.as_str()).bind(task).fetch_one(&mut *tx).await?;
            out.push(DelegationPlanEntry {
                task: task.clone(),
                readiness,
                queued_dependents: uint(dependents)?,
                deadline_ms: uint(deadline)?,
                ordinal: uint(ordinal)?,
            });
        }
        out.sort_by(|a, b| {
            (b.readiness == DelegationReadiness::Ready)
                .cmp(&(a.readiness == DelegationReadiness::Ready))
                .then_with(|| b.queued_dependents.cmp(&a.queued_dependents))
                .then_with(|| a.deadline_ms.cmp(&b.deadline_ms))
                .then_with(|| a.ordinal.cmp(&b.ordinal))
        });
        tx.commit().await?;
        Ok(out)
    }
}
