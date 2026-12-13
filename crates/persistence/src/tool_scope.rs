//! F01 projection for F17 tool selection. Read-only and owner-bound.
//! A matching scope is NOT an approval, dispatch ticket or policy grant.
use crate::{Instance, Result, StoreError};
use ai_domain::ConversationId;
use ai_tool_broker::Scope;

impl Instance {
    /// Resolve scope from the canonical live conversation catalog. The caller
    /// must obtain uid independently from the authenticated local host.
    pub async fn live_tool_scope(&self, uid: u32, chat: &ConversationId) -> Result<Option<Scope>> {
        Ok(self
            .live_subagent_scope(uid, chat)
            .await?
            .map(|(owner, reference)| Scope {
                owner,
                workspace: reference.workspace,
                project: Some(reference.project),
                conversation: Some(chat.clone()),
            }))
    }

    /// Reject stale, unbound, cross-owner or forged scope metadata. This is a
    /// preflight only; the future F01 journal must recheck inside its
    /// transaction before issuing an execution intent.
    pub async fn verify_live_tool_scope(&self, uid: u32, claimed: &Scope) -> Result<()> {
        let chat = claimed
            .conversation
            .as_ref()
            .ok_or(StoreError::CatalogUnavailable)?;
        if self.live_tool_scope(uid, chat).await?.as_ref() != Some(claimed) {
            return Err(StoreError::CatalogUnavailable);
        }
        Ok(())
    }
}

impl Instance {
    /// Resolve a standalone automation's exact project scope from F01.
    /// No conversation history, model grant or execution permission is implied.
    pub async fn live_scheduler_scope(
        &self,
        uid: u32,
        project: &ai_domain::ProjectId,
    ) -> Result<Option<Scope>> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT l.owner_id,p.workspace_id FROM local_owner l
             JOIN owner_project p USING(owner_id)
             JOIN owner_workspace w USING(owner_id,workspace_id)
             WHERE l.singleton=1 AND l.linux_uid=? AND p.project_id=?
             AND p.retired=0 AND w.retired=0",
        )
        .bind(i64::from(uid))
        .bind(project.as_str())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|(owner, workspace)| {
            Ok(Scope {
                owner: ai_domain::OwnerId::parse(&owner).map_err(|_| StoreError::Integrity)?,
                workspace: ai_domain::WorkspaceId::parse(&workspace)
                    .map_err(|_| StoreError::Integrity)?,
                project: Some(project.clone()),
                conversation: None,
            })
        })
        .transpose()
    }

    /// Check the exact standalone project scope, not a caller's owner claim.
    /// Dispatch must independently revalidate the live grant and worker fence.
    pub async fn verify_live_scheduler_scope(&self, uid: u32, claimed: &Scope) -> Result<()> {
        let project = claimed
            .project
            .as_ref()
            .ok_or(StoreError::CatalogUnavailable)?;
        if self.live_scheduler_scope(uid, project).await?.as_ref() != Some(claimed) {
            return Err(StoreError::CatalogUnavailable);
        }
        Ok(())
    }
}
