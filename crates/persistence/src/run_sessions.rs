//! Owner-scoped logical references only; no runtime or filesystem authority.
use crate::{Instance, ProjectRef, Result, StoreError};
use ai_domain::{ConversationId, ProjectId, RunId, SessionId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSessionRef {
    pub session: SessionId,
    pub conversation: ConversationId,
    pub project: Option<ProjectRef>,
}
impl Instance {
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
