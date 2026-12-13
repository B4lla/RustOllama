//! F01 v17/v18 observational projection. No answer contents, actor refs,
//! argument/target hashes, policy evaluation, approvals or dispatch authority.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, RunId, SessionId};
const PAGE: usize = 15;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    Questions {
        pending_only: bool,
        after: Option<String>,
    },
    Calls {
        pending_only: bool,
        after: Option<String>,
    },
    Answers {
        question: String,
        after: u64,
    },
    Events {
        call: String,
        after: u64,
    },
}
macro_rules! states {
    ($name:ident{$($v:ident=>$s:literal),+$(,)?})=>{
        #[derive(Debug,Clone,Copy,PartialEq,Eq)]
        pub enum $name{$($v),+}
        impl $name{
            fn parse(s:&str)->Result<Self>{match s{$($s=>Ok(Self::$v),)+_=>Err(StoreError::Integrity)}}
            pub fn as_str(self)->&'static str{match self{$(Self::$v=>$s,)+}}
        }
    };
}
states!(QuestionState{Pending=>"pending",Answered=>"answered",Cancelled=>"cancelled",Expired=>"expired",Resumed=>"resumed",Failed=>"failed"});
states!(CallState{Pending=>"pending",Denied=>"denied",DispatchIntent=>"dispatch_intent",Unknown=>"unknown",Succeeded=>"succeeded",Failed=>"failed",Cancelled=>"cancelled"});
states!(ToolAction{Read=>"read",Write=>"write",Execute=>"execute",Network=>"network",Credential=>"credential",Delete=>"delete",GitMutation=>"git_mutation",Install=>"install"});
states!(ApprovalDecision{Approved=>"approved",Denied=>"denied"});
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub run: RunId,
    pub session: SessionId,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub expires_ms: Option<u64>,
    pub state: QuestionState,
    pub answer_versions: u64,
    pub complete: bool,
    pub blockers: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedApproval {
    pub decision: ApprovalDecision,
    pub issued_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub run: RunId,
    pub session: SessionId,
    pub tool: String,
    pub action: ToolAction,
    pub created_ms: u64,
    pub deadline_ms: u64,
    pub state: CallState,
    pub approval: Option<RecordedApproval>,
    pub events: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub version: u64,
    pub answered_ms: u64,
    pub complete: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub sequence: u64,
    pub recorded_ms: u64,
    pub state: CallState,
    pub approval_recorded: bool,
    pub evidence_recorded: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    Questions {
        pending_only: bool,
        rows: Vec<Question>,
        next: Option<String>,
    },
    Calls {
        pending_only: bool,
        rows: Vec<Call>,
        next: Option<String>,
    },
    Answers {
        question: Question,
        rows: Vec<Answer>,
        next: Option<u64>,
    },
    Events {
        call: Call,
        rows: Vec<Event>,
        next: Option<u64>,
    },
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn id(s: String) -> Result<String> {
    if valid_id(&s) {
        Ok(s)
    } else {
        Err(StoreError::Integrity)
    }
}
fn n(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| StoreError::Integrity)
}
fn bit(n: i64) -> Result<bool> {
    match n {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(StoreError::Integrity),
    }
}
fn cursor(s: Option<&str>) -> Result<&str> {
    match s {
        Some(s) if valid_id(s) => Ok(s),
        None => Ok(""),
        _ => Err(StoreError::InvalidCatalogPage),
    }
}
type QRow = (
    String,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    String,
    i64,
    i64,
    i64,
);
type CRow = (
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    i64,
);
fn question(r: QRow) -> Result<Question> {
    let (qid, run, session, created, updated, expires, state, versions, complete, blockers) = r;
    let q = Question {
        id: id(qid)?,
        run: RunId::parse(&run).map_err(|_| StoreError::Integrity)?,
        session: SessionId::parse(&session).map_err(|_| StoreError::Integrity)?,
        created_ms: n(created)?,
        updated_ms: n(updated)?,
        expires_ms: expires.map(n).transpose()?,
        state: QuestionState::parse(&state)?,
        answer_versions: n(versions)?,
        complete: bit(complete)?,
        blockers: n(blockers)?,
    };
    if q.updated_ms < q.created_ms
        || q.expires_ms.is_some_and(|e| e <= q.created_ms)
        || q.complete
            != matches!(
                q.state,
                QuestionState::Answered | QuestionState::Resumed | QuestionState::Failed
            )
        || (q.complete && q.answer_versions == 0)
        || (q.state == QuestionState::Expired && q.expires_ms.is_none_or(|e| q.updated_ms < e))
    {
        return Err(StoreError::Integrity);
    }
    Ok(q)
}
fn call(r: CRow) -> Result<Call> {
    let (
        cid,
        run,
        session,
        tool,
        action,
        created,
        deadline,
        state,
        decision,
        issued,
        expires,
        events,
    ) = r;
    let approval = match (decision, issued, expires) {
        (None, None, None) => None,
        (Some(d), Some(i), Some(e)) => Some(RecordedApproval {
            decision: ApprovalDecision::parse(&d)?,
            issued_ms: n(i)?,
            expires_ms: n(e)?,
        }),
        _ => return Err(StoreError::Integrity),
    };
    let c = Call {
        id: id(cid)?,
        run: RunId::parse(&run).map_err(|_| StoreError::Integrity)?,
        session: SessionId::parse(&session).map_err(|_| StoreError::Integrity)?,
        tool: id(tool)?,
        action: ToolAction::parse(&action)?,
        created_ms: n(created)?,
        deadline_ms: n(deadline)?,
        state: CallState::parse(&state)?,
        approval,
        events: n(events)?,
    };
    if c.deadline_ms <= c.created_ms
        || (c.events == 0) != (c.state == CallState::Pending)
        || c.approval.as_ref().is_some_and(|a| {
            a.issued_ms < c.created_ms
                || a.expires_ms > c.deadline_ms
                || a.expires_ms
                    .checked_sub(a.issued_ms)
                    .is_none_or(|v| v == 0 || v > 300000)
        })
    {
        return Err(StoreError::Integrity);
    }
    Ok(c)
}
const Q:&str="SELECT q.question_id,q.run_id,q.session_id,q.created_ms,q.updated_ms,q.expires_ms,q.state,
 (SELECT count(*) FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id),
 EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=q.owner_id AND a.question_id=q.question_id AND a.complete=1),
 (SELECT count(*) FROM question_blocker b WHERE b.owner_id=q.owner_id AND b.question_id=q.question_id)
 FROM local_owner l JOIN question_request q USING(owner_id)
 JOIN conversation_session s ON s.owner_id=q.owner_id AND s.session_id=q.session_id
 JOIN run_session r ON r.owner_id=q.owner_id AND r.run_id=q.run_id AND r.session_id=q.session_id
 WHERE l.singleton=1 AND l.linux_uid=?1 AND s.conversation_id=?2";
const C:&str="SELECT i.call_id,i.run_id,i.session_id,i.tool_id,i.action,i.created_ms,i.deadline_ms,t.state,a.decision,a.issued_ms,a.expires_ms,
 (SELECT count(*) FROM tool_call_event e WHERE e.owner_id=i.owner_id AND e.call_id=i.call_id)
 FROM local_owner l JOIN tool_call_intent i USING(owner_id)
 JOIN conversation_session s ON s.owner_id=i.owner_id AND s.session_id=i.session_id
 JOIN run_session r ON r.owner_id=i.owner_id AND r.run_id=i.run_id AND r.session_id=i.session_id
 JOIN tool_call_status t ON t.owner_id=i.owner_id AND t.call_id=i.call_id
 LEFT JOIN tool_approval a ON a.owner_id=i.owner_id AND a.call_id=i.call_id
 WHERE l.singleton=1 AND l.linux_uid=?1 AND s.conversation_id=?2";
fn page<T, K: Ord + Clone>(
    mut rows: Vec<T>,
    key: impl Fn(&T) -> K,
    after: Option<K>,
) -> Result<(Vec<T>, Option<K>)> {
    if rows.len() > PAGE + 1
        || rows.windows(2).any(|p| key(&p[0]) >= key(&p[1]))
        || rows
            .first()
            .is_some_and(|r| after.as_ref().is_some_and(|a| key(r) <= *a))
    {
        return Err(StoreError::Integrity);
    }
    let next = if rows.len() > PAGE {
        rows.truncate(PAGE);
        rows.last().map(key)
    } else {
        None
    };
    Ok((rows, next))
}
pub(super) async fn read(
    db: &Instance,
    uid: u32,
    chat: &ConversationId,
    query: Query,
) -> Result<View> {
    let uid = i64::from(uid);
    let chat = chat.as_str();
    let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND c.conversation_id=? AND c.deleted_ms IS NULL)")
        .bind(uid).bind(chat).fetch_one(&db.pool).await?;
    if exists != 1 {
        return Err(StoreError::HistoryUnavailable);
    }
    // Use the canonical integrity queries rather than trusting isolated rows
    // with an inconsistent answer history or authorization event chain.
    for sql in [
        include_str!("../../../queries/question_metadata_integrity.sql"),
        include_str!("../../../queries/tool_authority_integrity.sql"),
    ] {
        let bad: i64 = sqlx::query_scalar(sql).fetch_one(&db.pool).await?;
        if bad != 0 {
            return Err(StoreError::Integrity);
        }
    }
    match query {
        Query::Questions {
            pending_only,
            after,
        } => {
            let sql = format!(
                "{Q} AND q.question_id>?3 AND (?4=0 OR q.state='pending') ORDER BY q.question_id LIMIT 16"
            );
            let raw: Vec<QRow> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(chat)
                .bind(cursor(after.as_deref())?)
                .bind(if pending_only { 1_i64 } else { 0_i64 })
                .fetch_all(&db.pool)
                .await?;
            let rows = raw.into_iter().map(question).collect::<Result<Vec<_>>>()?;
            let (rows, next) = page(rows, |r| r.id.clone(), after)?;
            Ok(View::Questions {
                pending_only,
                rows,
                next,
            })
        }
        Query::Calls {
            pending_only,
            after,
        } => {
            let sql = format!(
                "{C} AND i.call_id>?3 AND (?4=0 OR t.state='pending') ORDER BY i.call_id LIMIT 16"
            );
            let raw: Vec<CRow> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(chat)
                .bind(cursor(after.as_deref())?)
                .bind(if pending_only { 1_i64 } else { 0_i64 })
                .fetch_all(&db.pool)
                .await?;
            let rows = raw.into_iter().map(call).collect::<Result<Vec<_>>>()?;
            let (rows, next) = page(rows, |r| r.id.clone(), after)?;
            Ok(View::Calls {
                pending_only,
                rows,
                next,
            })
        }
        Query::Answers {
            question: qid,
            after,
        } => {
            if !valid_id(&qid) {
                return Err(StoreError::InvalidCatalogPage);
            }
            let sql = format!("{Q} AND q.question_id=?3");
            let parent: QRow = sqlx::query_as(&sql)
                .bind(uid)
                .bind(chat)
                .bind(&qid)
                .fetch_optional(&db.pool)
                .await?
                .ok_or(StoreError::HistoryUnavailable)?;
            let question = question(parent)?;
            if after > question.answer_versions {
                return Err(StoreError::InvalidCatalogPage);
            }
            let raw:Vec<(i64,i64,i64)>=sqlx::query_as("SELECT a.version,a.answered_ms,a.complete FROM question_answer a JOIN local_owner l USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND a.question_id=? AND a.version>? ORDER BY a.version LIMIT 16")
                .bind(uid).bind(&qid).bind(i64::try_from(after).map_err(|_|StoreError::IntegerRange)?).fetch_all(&db.pool).await?;
            let rows = raw
                .into_iter()
                .map(|(v, t, c)| {
                    Ok(Answer {
                        version: n(v)?,
                        answered_ms: n(t)?,
                        complete: bit(c)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            if rows.iter().enumerate().any(|(i, r)| {
                after.checked_add(i as u64 + 1) != Some(r.version)
                    || r.version > question.answer_versions
                    || r.answered_ms < question.created_ms
                    || question.expires_ms.is_some_and(|e| r.answered_ms >= e)
                    || (r.complete && (r.version != question.answer_versions || !question.complete))
            }) {
                return Err(StoreError::Integrity);
            }
            let (rows, next) = page(rows, |r| r.version, Some(after))?;
            Ok(View::Answers {
                question,
                rows,
                next,
            })
        }
        Query::Events { call: cid, after } => {
            if !valid_id(&cid) {
                return Err(StoreError::InvalidCatalogPage);
            }
            let sql = format!("{C} AND i.call_id=?3");
            let parent: CRow = sqlx::query_as(&sql)
                .bind(uid)
                .bind(chat)
                .bind(&cid)
                .fetch_optional(&db.pool)
                .await?
                .ok_or(StoreError::HistoryUnavailable)?;
            let call = call(parent)?;
            if after > call.events {
                return Err(StoreError::InvalidCatalogPage);
            }
            let raw:Vec<(i64,i64,String,i64,i64)>=sqlx::query_as("SELECT e.seq,e.recorded_ms,e.state,e.approval_id IS NOT NULL,e.evidence_hash IS NOT NULL FROM tool_call_event e JOIN local_owner l USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND e.call_id=? AND e.seq>? ORDER BY e.seq LIMIT 16")
                .bind(uid).bind(&cid).bind(i64::try_from(after).map_err(|_|StoreError::IntegerRange)?).fetch_all(&db.pool).await?;
            let rows = raw
                .into_iter()
                .map(|(s, t, state, a, e)| {
                    Ok(Event {
                        sequence: n(s)?,
                        recorded_ms: n(t)?,
                        state: CallState::parse(&state)?,
                        approval_recorded: bit(a)?,
                        evidence_recorded: bit(e)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            if rows.iter().enumerate().any(|(i, r)| {
                after.checked_add(i as u64 + 1) != Some(r.sequence)
                    || r.sequence > call.events
                    || r.recorded_ms < call.created_ms
                    || r.state == CallState::Pending
                    || r.approval_recorded != (r.state == CallState::DispatchIntent)
                    || (r.sequence == call.events && r.state != call.state)
            }) {
                return Err(StoreError::Integrity);
            }
            let (rows, next) = page(rows, |r| r.sequence, Some(after))?;
            Ok(View::Events { call, rows, next })
        }
    }
}
