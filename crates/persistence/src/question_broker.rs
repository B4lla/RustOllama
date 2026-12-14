//! Durable offline question metadata, scoped by a trusted local UID and exact
//! session/run. CAS references are not content validation or consent. No task
//! dispatch, provider callbacks, tool approvals or automatic resume.
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};
use ai_domain::{JobId, RunId, SessionId};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionState {
    Pending,
    Answered,
    Cancelled,
    Expired,
    Resumed,
    Failed,
}
impl QuestionState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(Self::Pending),
            "answered" => Ok(Self::Answered),
            "cancelled" => Ok(Self::Cancelled),
            "expired" => Ok(Self::Expired),
            "resumed" => Ok(Self::Resumed),
            "failed" => Ok(Self::Failed),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionDraft {
    pub id: String,
    pub run: RunId,
    pub session: SessionId,
    pub spec: ScheduleArtifact,
    pub provider_request: Option<String>,
    pub workspace_revision: Option<[u8; 32]>,
    pub expires_ms: Option<u64>,
    pub blockers: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerDraft {
    pub idempotency_key: String,
    pub artifact: ScheduleArtifact,
    /// Host must validate the typed response against the original spec before
    /// marking it complete; the store cannot inspect the referenced payload.
    pub complete: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerReceipt {
    pub version: u64,
    pub answered_ms: u64,
    pub complete: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionSummary {
    pub id: String,
    pub run: RunId,
    pub state: QuestionState,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub expires_ms: Option<u64>,
    pub answer_version: u64,
    pub blockers: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPage {
    pub records: Vec<QuestionSummary>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerPage {
    pub records: Vec<AnswerReceipt>,
    pub next: Option<u64>,
}

fn valid_id(id: &str) -> bool {
    JobId::parse(id).is_ok()
}
fn valid_artifact(a: &ScheduleArtifact) -> bool {
    valid_id(&a.id) && a.hash != [0; 32]
}
async fn session_owner(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    session: &SessionId,
) -> Result<String> {
    owner(tx, uid, &PreferenceScope::Session(session.clone())).await
}
async fn question(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    id: &str,
) -> Result<(QuestionState, i64)> {
    if !valid_id(id) {
        return Err(StoreError::QuestionTransition);
    }
    let row:Option<(String,i64)>=sqlx::query_as("SELECT q.state,coalesce((SELECT max(a.version) FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id),0) FROM question_request q WHERE q.owner_id=? AND q.session_id=? AND q.question_id=?")
        .bind(owner).bind(session.as_str()).bind(id).fetch_optional(&mut **tx).await?;
    match row {
        Some((state, version)) if version >= 0 => Ok((QuestionState::parse(&state)?, version)),
        Some(_) => Err(StoreError::Integrity),
        None => Err(StoreError::QuestionTransition),
    }
}
impl Instance {
    /// Atomic request and immutable blocker references. The existing run/session
    /// and exact CAS metadata must exist. Blocker labels do not modify a DAG.
    pub async fn create_question(&mut self, uid: u32, d: &QuestionDraft, now: u64) -> Result<()> {
        if !valid_id(&d.id)
            || !valid_artifact(&d.spec)
            || d.provider_request.as_ref().is_some_and(|p| !valid_id(p))
            || d.workspace_revision == Some([0; 32])
            || d.expires_ms.is_some_and(|v| v <= now)
            || d.blockers.len() > 128
            || d.blockers.iter().any(|b| !valid_id(b))
            || d.blockers.iter().collect::<BTreeSet<_>>().len() != d.blockers.len()
        {
            return Err(StoreError::QuestionTransition);
        }
        let now = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, &d.session).await?;
        sqlx::query("INSERT INTO question_request(owner_id,question_id,run_id,session_id,provider_request_id,workspace_revision_hash,spec_ref,spec_hash,created_ms,expires_ms,updated_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.id).bind(d.run.as_str()).bind(d.session.as_str()).bind(d.provider_request.as_deref())
            .bind(d.workspace_revision.as_ref().map(|h|h.as_slice())).bind(&d.spec.id).bind(d.spec.hash.as_slice())
            .bind(now).bind(d.expires_ms.map(int).transpose()?).bind(now).execute(&mut *tx).await?;
        for task in &d.blockers {
            sqlx::query("INSERT INTO question_blocker(owner_id,question_id,task_id) VALUES(?,?,?)")
                .bind(&owner)
                .bind(&d.id)
                .bind(task)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Compare-and-append partial or final answer. Exact duplicate retries return
    /// the original receipt; a reused key with different intent is rejected.
    /// Final answer changes only question metadata via the v17 trigger.
    pub async fn record_question_answer(
        &mut self,
        uid: u32,
        session: &SessionId,
        id: &str,
        expected_version: u64,
        d: &AnswerDraft,
        now: u64,
    ) -> Result<AnswerReceipt> {
        if !valid_id(id) || !valid_id(&d.idempotency_key) || !valid_artifact(&d.artifact) {
            return Err(StoreError::QuestionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let (state, current) = question(&mut tx, &owner, session, id).await?;
        let next = int(expected_version)?
            .checked_add(1)
            .ok_or(StoreError::IntegerRange)?;
        let existing:Option<(String,String,i64,String,Vec<u8>,i64,i64)>=sqlx::query_as("SELECT question_id,session_id,version,answer_ref,answer_hash,answered_ms,complete FROM question_answer WHERE owner_id=? AND idempotency_key=?")
            .bind(&owner).bind(&d.idempotency_key).fetch_optional(&mut *tx).await?;
        let complete = if d.complete { 1_i64 } else { 0_i64 };
        if let Some((q, s, v, r, h, t, c)) = existing {
            if q != id
                || s != session.as_str()
                || v != next
                || r != d.artifact.id
                || h.as_slice() != d.artifact.hash.as_slice()
                || c != complete
            {
                return Err(StoreError::QuestionTransition);
            }
            let receipt = AnswerReceipt {
                version: uint(v)?,
                answered_ms: uint(t)?,
                complete: d.complete,
            };
            tx.commit().await?;
            return Ok(receipt);
        }
        if state != QuestionState::Pending || current != int(expected_version)? || next > 128 {
            return Err(StoreError::QuestionTransition);
        }
        let now = int(now)?;
        sqlx::query("INSERT INTO question_answer(owner_id,question_id,session_id,version,idempotency_key,answer_ref,answer_hash,answered_ms,complete) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(id).bind(session.as_str()).bind(next).bind(&d.idempotency_key)
            .bind(&d.artifact.id).bind(d.artifact.hash.as_slice()).bind(now).bind(complete).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(AnswerReceipt {
            version: uint(next)?,
            answered_ms: uint(now)?,
            complete: d.complete,
        })
    }

    /// Cancels pending question metadata only, not a run or external request.
    /// The last observed answer version must still match.
    pub async fn cancel_question(
        &mut self,
        uid: u32,
        session: &SessionId,
        id: &str,
        expected_version: u64,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let (state, current) = question(&mut tx, &owner, session, id).await?;
        if state != QuestionState::Pending || current != int(expected_version)? {
            return Err(StoreError::QuestionTransition);
        }
        let n=sqlx::query("UPDATE question_request SET state='cancelled',updated_ms=? WHERE owner_id=? AND session_id=? AND question_id=? AND state='pending'")
            .bind(int(now)?).bind(&owner).bind(session.as_str()).bind(id).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::QuestionTransition);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Explicit expiry sweep limited to exact live session and absolute UTC
    /// expiry. Does not advance DAGs, provider sessions or run state.
    pub async fn expire_questions(
        &mut self,
        uid: u32,
        session: &SessionId,
        now: u64,
        limit: u32,
    ) -> Result<u64> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::QuestionTransition);
        }
        let now = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let n=sqlx::query("UPDATE question_request SET state='expired',updated_ms=? WHERE (owner_id,question_id) IN (SELECT q.owner_id,q.question_id FROM question_request q WHERE q.owner_id=? AND q.session_id=? AND q.state='pending' AND q.expires_ms<=? AND q.updated_ms<=? AND NOT EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id AND a.answered_ms>?) ORDER BY q.expires_ms,q.question_id LIMIT ?)")
            .bind(now).bind(&owner).bind(session.as_str()).bind(now).bind(now).bind(now).bind(i64::from(limit)).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok(n)
    }

    /// Redacted metadata only, including terminal states and partial versions.
    /// The exact live session must still be bound to the local owner.
    pub async fn list_questions(
        &self,
        uid: u32,
        session: &SessionId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<QuestionPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::QuestionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        let rows:Vec<(String,String,String,i64,i64,Option<i64>,i64,i64)>=sqlx::query_as("SELECT q.question_id,q.run_id,q.state,q.created_ms,q.updated_ms,q.expires_ms,coalesce((SELECT max(a.version) FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id),0),(SELECT count(*) FROM question_blocker b WHERE b.owner_id=q.owner_id AND b.question_id=q.question_id) FROM question_request q WHERE q.owner_id=? AND q.session_id=? AND q.question_id>? ORDER BY q.question_id LIMIT ?")
            .bind(&owner).bind(session.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, run, state, created, updated, expires, version, blockers) in rows {
            if !valid_id(&id) || updated < created || expires.is_some_and(|e| e <= created) {
                return Err(StoreError::Integrity);
            }
            records.push(QuestionSummary {
                id,
                run: RunId::parse(&run).map_err(|_| StoreError::Integrity)?,
                state: QuestionState::parse(&state)?,
                created_ms: uint(created)?,
                updated_ms: uint(updated)?,
                expires_ms: expires.map(uint).transpose()?,
                answer_version: uint(version)?,
                blockers: uint(blockers)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(QuestionPage { records, next })
    }

    pub async fn list_question_answers(
        &self,
        uid: u32,
        session: &SessionId,
        id: &str,
        after: u64,
        limit: u32,
    ) -> Result<AnswerPage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::QuestionTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = session_owner(&mut tx, uid, session).await?;
        question(&mut tx, &owner, session, id).await?;
        let rows:Vec<(i64,i64,i64)>=sqlx::query_as("SELECT version,answered_ms,complete FROM question_answer WHERE owner_id=? AND question_id=? AND session_id=? AND version>? ORDER BY version LIMIT ?")
            .bind(&owner).bind(id).bind(session.as_str()).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut previous = after;
        for (version, answered, complete) in rows {
            let version = uint(version)?;
            if previous.checked_add(1) != Some(version) || !matches!(complete, 0 | 1) {
                return Err(StoreError::Integrity);
            }
            previous = version;
            records.push(AnswerReceipt {
                version,
                answered_ms: uint(answered)?,
                complete: complete == 1,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.version)
        } else {
            None
        };
        tx.commit().await?;
        Ok(AnswerPage { records, next })
    }
}
