//! Offline owner-scoped catalog. No filesystem or runtime authority.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, OwnerId, ProjectId, SessionId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    pub retired: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub id: ProjectId,
    pub workspace: WorkspaceId,
    pub retired: bool,
    pub display_name: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub workspace: WorkspaceId,
    pub project: ProjectId,
}
fn changed(n: u64) -> Result<()> {
    if n == 1 {
        Ok(())
    } else {
        Err(StoreError::CatalogUnavailable)
    }
}
pub const MAX_PROJECT_NAME_BYTES: usize = 256;
pub(super) fn valid_display_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROJECT_NAME_BYTES
        && name.trim() == name
        && !name.chars().any(char::is_control)
}
pub(super) fn page(limit: u32) -> Result<i64> {
    if !(1..=16).contains(&limit) {
        return Err(StoreError::InvalidCatalogPage);
    }
    Ok(i64::from(limit))
}
fn reference(row: (String, String)) -> Result<ProjectRef> {
    Ok(ProjectRef {
        workspace: WorkspaceId::parse(&row.0).map_err(|_| StoreError::Integrity)?,
        project: ProjectId::parse(&row.1).map_err(|_| StoreError::Integrity)?,
    })
}
impl Instance {
    pub async fn create_workspace(&mut self, uid: u32, id: &WorkspaceId) -> Result<()> {
        changed(
            sqlx::query(include_str!("../queries/create_workspace.sql"))
                .bind(i64::from(uid))
                .bind(id.as_str())
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    pub async fn create_project(
        &mut self,
        uid: u32,
        id: &ProjectId,
        workspace: &WorkspaceId,
    ) -> Result<()> {
        changed(
            sqlx::query(include_str!("../queries/create_project.sql"))
                .bind(i64::from(uid))
                .bind(id.as_str())
                .bind(workspace.as_str())
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    /// Edit the presentation label without changing IDs, paths or permissions.
    pub async fn rename_project(
        &mut self,
        uid: u32,
        id: &ProjectId,
        display_name: &str,
    ) -> Result<()> {
        if !valid_display_name(display_name) {
            return Err(StoreError::InvalidProjectName);
        }
        changed(
            sqlx::query(include_str!("../queries/rename_project.sql"))
                .bind(i64::from(uid))
                .bind(id.as_str())
                .bind(display_name)
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    pub async fn bind_conversation_project(
        &mut self,
        uid: u32,
        chat: &ConversationId,
        project: &ProjectId,
    ) -> Result<()> {
        changed(
            sqlx::query(include_str!("../queries/bind_conversation_project.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .bind(project.as_str())
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    pub async fn retire_workspace(&mut self, uid: u32, id: &WorkspaceId) -> Result<()> {
        changed(
            sqlx::query(include_str!("../queries/retire_workspace.sql"))
                .bind(i64::from(uid))
                .bind(id.as_str())
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    pub async fn retire_project(&mut self, uid: u32, id: &ProjectId) -> Result<()> {
        changed(
            sqlx::query(include_str!("../queries/retire_project.sql"))
                .bind(i64::from(uid))
                .bind(id.as_str())
                .execute(&self.pool)
                .await?
                .rows_affected(),
        )
    }
    pub async fn list_workspaces(
        &self,
        uid: u32,
        after: Option<&WorkspaceId>,
        limit: u32,
    ) -> Result<Vec<WorkspaceRecord>> {
        let rows: Vec<(String, bool)> =
            sqlx::query_as(include_str!("../queries/list_workspaces.sql"))
                .bind(i64::from(uid))
                .bind(after.map_or("", WorkspaceId::as_str))
                .bind(page(limit)?)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, retired)| {
                Ok(WorkspaceRecord {
                    id: WorkspaceId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    retired,
                })
            })
            .collect()
    }
    pub async fn list_projects(
        &self,
        uid: u32,
        workspace: &WorkspaceId,
        after: Option<&ProjectId>,
        limit: u32,
    ) -> Result<Vec<ProjectRecord>> {
        let rows: Vec<(String, String, bool, String)> =
            sqlx::query_as(include_str!("../queries/list_named_projects.sql"))
                .bind(i64::from(uid))
                .bind(workspace.as_str())
                .bind(after.map_or("", ProjectId::as_str))
                .bind(page(limit)?)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(id, workspace, retired, display_name)| {
                if !valid_display_name(&display_name) {
                    return Err(StoreError::Integrity);
                }
                Ok(ProjectRecord {
                    id: ProjectId::parse(&id).map_err(|_| StoreError::Integrity)?,
                    workspace: WorkspaceId::parse(&workspace).map_err(|_| StoreError::Integrity)?,
                    retired,
                    display_name,
                })
            })
            .collect()
    }
    pub async fn conversation_project(
        &self,
        uid: u32,
        chat: &ConversationId,
    ) -> Result<Option<ProjectRef>> {
        let row: Option<(String, String)> =
            sqlx::query_as(include_str!("../queries/conversation_project_ref.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(reference).transpose()
    }
    /// Resolve scope from the bound OS principal and a live conversation,
    /// not from owner, project or workspace claims supplied by a caller.
    pub async fn live_subagent_scope(
        &self,
        uid: u32,
        chat: &ConversationId,
    ) -> Result<Option<(OwnerId, ProjectRef)>> {
        let row: Option<(String, String, String)> =
            sqlx::query_as(include_str!("../queries/live_subagent_scope.sql"))
                .bind(i64::from(uid))
                .bind(chat.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(owner, workspace, project)| {
            let owner = OwnerId::parse(&owner).map_err(|_| StoreError::Integrity)?;
            Ok((owner, reference((workspace, project))?))
        })
        .transpose()
    }

    pub async fn session_project(
        &self,
        uid: u32,
        session: &SessionId,
    ) -> Result<Option<ProjectRef>> {
        let row: Option<(String, String)> =
            sqlx::query_as(include_str!("../queries/session_project_ref.sql"))
                .bind(i64::from(uid))
                .bind(session.as_str())
                .fetch_optional(&self.pool)
                .await?;
        row.map(reference).transpose()
    }
}
