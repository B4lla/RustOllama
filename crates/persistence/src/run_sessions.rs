//! Owner-scoped logical references only; no runtime or filesystem authority.
use crate::{Instance, ProjectRef, Result, StoreError};
use ai_domain::{ConversationId, ProjectId, RunId, SessionId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSessionRef {
    pub session: SessionId,
    pub conversation: ConversationId,
    pub project: Option<ProjectRef>,
}
pub(crate) const FIRST_UNBOUND_MODEL_RUN_SQL:&str="SELECT EXISTS(SELECT 1 FROM run_session b JOIN local_owner l USING(owner_id) JOIN conversation_session s USING(owner_id,session_id) JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id WHERE l.singleton=1 AND l.linux_uid=?1 AND b.session_id=?2 AND b.run_id=?3 AND r.state='model' AND r.last_seq=3 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND NOT EXISTS(SELECT 1 FROM provider_session_binding p WHERE p.owner_id=b.owner_id AND p.session_id=b.session_id) AND NOT EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=b.owner_id AND t.run_id=b.run_id) AND NOT EXISTS(SELECT 1 FROM run_session x WHERE x.owner_id=b.owner_id AND x.session_id=b.session_id AND x.run_id<>b.run_id))";

impl Instance {
    /// Exact model event head for a live session/run. No native outcome
    /// or permission is inferred from this local metadata.
    pub async fn model_run_sequence(&self,uid:u32,session:&SessionId,run:&RunId)->Result<Option<u64>>{
        let seq:Option<i64>=sqlx::query_scalar("SELECT r.last_seq FROM run_session b JOIN local_owner l USING(owner_id) JOIN conversation_session s USING(owner_id,session_id) JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id WHERE l.singleton=1 AND l.linux_uid=?1 AND b.session_id=?2 AND b.run_id=?3 AND r.state='model' AND s.closed_ms IS NULL AND c.deleted_ms IS NULL")
            .bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str()).fetch_optional(&self.pool).await?;
        seq.map(|n|u64::try_from(n).ok().filter(|n|*n>0).ok_or(StoreError::Integrity)).transpose()
    }
    /// A fresh successor has exactly the local model admission head and
    /// no native turn receipt. Existing receipts must be reconciled, not
    /// used to dispatch a replacement prompt.
    pub async fn unbound_model_turn(&self,uid:u32,session:&SessionId,run:&RunId)->Result<bool>{
        let yes:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM run_session b JOIN local_owner l USING(owner_id) JOIN conversation_session s USING(owner_id,session_id) JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id WHERE l.singleton=1 AND l.linux_uid=?1 AND b.session_id=?2 AND b.run_id=?3 AND r.state='model' AND r.last_seq=3 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND NOT EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=b.owner_id AND t.run_id=b.run_id) AND NOT EXISTS(SELECT 1 FROM run_session x JOIN run y USING(owner_id,run_id) WHERE x.owner_id=b.owner_id AND x.session_id=b.session_id AND x.run_id<>b.run_id AND y.state NOT IN ('completed','failed','cancelled','interrupted')))")
            .bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str()).fetch_one(&self.pool).await?;
        Ok(yes==1)
    }
    /// First native admission only. The caller must separately authenticate
    /// the provider, account, capability, workspace and physical process.
    /// No earlier or competing run, existing binding or terminal event can
    /// be repurposed as this first run. Read-only preflight, not a permit.
    pub async fn first_unbound_model_run(&self,uid:u32,session:&SessionId,run:&RunId)->Result<bool>{
        let yes:i64=sqlx::query_scalar(FIRST_UNBOUND_MODEL_RUN_SQL).bind(i64::from(uid)).bind(session.as_str()).bind(run.as_str()).fetch_one(&self.pool).await?;
        Ok(yes==1)
    }
    /// Unknown, unlinked or foreign run returns no reference. Closed sessions retain history.
    pub async fn run_session(&self, uid: u32, run: &RunId) -> Result<Option<RunSessionRef>> {
        let row: Option<(String, String, Option<String>, Option<String>)> =
            sqlx::query_as(include_str!("../queries/run_session_ref.sql"))
                .bind(i64::from(uid))
                .bind(run.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(session, conversation, workspace, project)| {
            let project = match (workspace, project) {
                (None, None) => None,
                (Some(w), Some(p)) => Some(ProjectRef {
                    workspace: WorkspaceId::parse(&w).map_err(|_| StoreError::Integrity)?,
                    project: ProjectId::parse(&p).map_err(|_| StoreError::Integrity)?,
                }),
                _ => return Err(StoreError::Integrity),
            };
            Ok(RunSessionRef {
                session: SessionId::parse(&session).map_err(|_| StoreError::Integrity)?,
                conversation: ConversationId::parse(&conversation)
                    .map_err(|_| StoreError::Integrity)?,
                project,
            })
        })
        .transpose()
    }
}
