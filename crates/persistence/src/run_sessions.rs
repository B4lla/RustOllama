//! Owner-scoped logical references only; no runtime or filesystem authority.
use crate::{Instance, ProjectRef, ProviderPrincipal, Result, StoreError};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, SessionId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSessionRef {
    pub session: SessionId,
    pub conversation: ConversationId,
    pub project: Option<ProjectRef>,
}
impl Instance {
    /// Unknown, unlinked or foreign run returns no reference. Closed sessions retain history.
    pub async fn run_session(&self, uid: u32, run: &RunId) -> Result<Option<RunSessionRef>> {
        let row: Option<(String, String, Option<String>, Option<String>)> = sqlx::query_as(include_str!("../queries/run_session_ref.sql"))
            .bind(i64::from(uid)).bind(run.as_str()).fetch_optional(&self.pool).await?;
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
                conversation: ConversationId::parse(&conversation).map_err(|_| StoreError::Integrity)?, project,
            })
        }).transpose()
    }
}

impl Instance {
    /// Principal-local admission check for an already queued provider run.
    /// Must be called under the exclusive Instance lease. Do not accept the
    /// UID from IPC; a closed session or deleted chat is never admissible.
    pub async fn provider_run_ready(&self, uid: u32, owner: &OwnerId, run: &RunId,
        session: &SessionId, conversation: &ConversationId,
    ) -> Result<bool> {
        self.provider_run_ready_for(ProviderPrincipal::Linux(uid),owner,run,session,conversation).await
    }
    pub async fn provider_run_ready_for(&self, principal: ProviderPrincipal<'_>, owner: &OwnerId, run: &RunId,
        session: &SessionId, conversation: &ConversationId,
    ) -> Result<bool> {
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await? {return Ok(false);}
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM run r
             JOIN run_session b ON b.owner_id=r.owner_id AND b.run_id=r.run_id
             JOIN conversation_session s ON s.owner_id=b.owner_id AND s.session_id=b.session_id
             JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
             WHERE r.owner_id=?1 AND r.run_id=?2
             AND s.session_id=?3 AND s.conversation_id=?4 AND r.state='queued'
             AND r.last_seq=1 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL)")
            .bind(owner.as_str()).bind(run.as_str()).bind(session.as_str()).bind(conversation.as_str())
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(exists == 1)
    }
}

impl Instance {
    pub async fn provider_run_session(&self, principal: ProviderPrincipal<'_>, owner:&OwnerId,
        run:&RunId)->Result<Option<RunSessionRef>> {
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await? {return Ok(None);}
        let row:Option<(String,String,Option<String>,Option<String>)>=sqlx::query_as(
            "SELECT b.session_id,s.conversation_id,p.workspace_id,p.project_id FROM run_session b
             JOIN conversation_session s USING(owner_id,session_id)
             LEFT JOIN conversation_project cp ON cp.owner_id=s.owner_id AND cp.conversation_id=s.conversation_id
             LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
             WHERE b.owner_id=?1 AND b.run_id=?2")
            .bind(owner.as_str()).bind(run.as_str()).fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        row.map(|(session,conversation,workspace,project)|{
            let project=match(workspace,project){
                (None,None)=>None,
                (Some(w),Some(p))=>Some(ProjectRef{
                    workspace:WorkspaceId::parse(&w).map_err(|_|StoreError::Integrity)?,
                    project:ProjectId::parse(&p).map_err(|_|StoreError::Integrity)?,
                }),
                _=>return Err(StoreError::Integrity),
            };
            Ok(RunSessionRef{session:SessionId::parse(&session).map_err(|_|StoreError::Integrity)?,
                conversation:ConversationId::parse(&conversation).map_err(|_|StoreError::Integrity)?,project})
        }).transpose()
    }
}

impl Instance {
    /// Preflight an authenticated conversation before allocating a provider
    /// job, creating a queued prompt or registering an in-memory thread.
    pub async fn provider_chat_admissible(&self, principal:ProviderPrincipal<'_>,
        owner:&OwnerId,session:&SessionId,conversation:&ConversationId,
        workspace:&WorkspaceId,project:Option<&ProjectId>,run:&RunId)->Result<bool>{
        let mut tx=self.pool.begin().await?;
        if !principal.matches(&mut *tx,owner).await?{return Ok(false);}
        let row:Option<(Option<String>,Option<String>)>=sqlx::query_as(
            "SELECT cp.project_id,p.workspace_id FROM conversation_session s
             JOIN conversation c USING(owner_id,conversation_id)
             LEFT JOIN conversation_project cp ON cp.owner_id=c.owner_id AND cp.conversation_id=c.conversation_id
             LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
             LEFT JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id
             WHERE s.owner_id=?1 AND s.session_id=?2 AND s.conversation_id=?3
             AND s.closed_ms IS NULL AND c.deleted_ms IS NULL
             AND (cp.project_id IS NULL OR (p.retired=0 AND w.retired=0))
             AND NOT EXISTS(SELECT 1 FROM run WHERE owner_id=?1 AND run_id=?4)")
            .bind(owner.as_str()).bind(session.as_str()).bind(conversation.as_str()).bind(run.as_str())
            .fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        Ok(match row{
            Some((None,None))=>project.is_none(),
            Some((Some(p),Some(w)))=>project.is_some_and(|id|id.as_str()==p)&&workspace.as_str()==w,
            _=>false,
        })
    }
}
