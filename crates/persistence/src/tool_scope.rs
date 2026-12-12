//! F01 projection for F17 tool selection. Read-only and owner-bound.
//! A matching scope is NOT an approval, dispatch ticket or policy grant.
use crate::{Instance, Result, StoreError};
use ai_domain::ConversationId;
use ai_tool_broker::Scope;

impl Instance {
    /// Resolve scope from the canonical live conversation catalog. The caller
    /// must obtain uid independently from the authenticated local host.
    pub async fn live_tool_scope(
        &self,
        uid: u32,
        chat: &ConversationId,
    ) -> Result<Option<Scope>> {
        Ok(self.live_subagent_scope(uid, chat).await?.map(|(owner, reference)| Scope {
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
        let chat = claimed.conversation.as_ref().ok_or(StoreError::CatalogUnavailable)?;
        if self.live_tool_scope(uid, chat).await?.as_ref() != Some(claimed) {
            return Err(StoreError::CatalogUnavailable);
        }
        Ok(())
    }
}
