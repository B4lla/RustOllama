//! Explicit local supervisor context staging; no auto-membership or export.
use crate::cas_metadata::{valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner};
use crate::{DelegationFence, Instance, PreferenceScope, Result, StoreError};
use ai_domain::{RunId, SessionId};
use sqlx::{Sqlite, Transaction};

pub(super) async fn check_delegated_context_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    revision: u64,
) -> Result<()> {
    let invalid:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) JOIN delegated_result x ON x.owner_id=i.owner_id AND x.session_id=i.session_id AND x.result_ref=i.content_ref WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? AND NOT EXISTS(SELECT 1 FROM context_delegated_current c WHERE c.owner_id=i.owner_id AND c.session_id=i.session_id AND c.item_id=i.item_id))")
        .bind(owner).bind(session.as_str()).bind(int(revision)?).fetch_one(&mut **tx).await?;
    if invalid != 0 {
        return Err(StoreError::ContextTransition);
    }
    Ok(())
}
impl Instance {
    /// Stage a single accepted result as local-only untrusted tool-result
    /// data in the same session. Retains the exact original CAS reference.
    /// Caller still must explicitly select it in a new context revision.
    pub async fn stage_agent_result_context(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        task: &str,
        f: &DelegationFence,
        expected: [u8; 32],
        item: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_id(task) || !valid_id(item) || !valid_hash(&expected) {
            return Err(StoreError::DelegationTransition);
        }
        let result = self
            .read_agent_result(uid, session, run, task, expected, true, 65536)
            .await?;
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        if current_workspace_snapshot_on(&mut tx, &owner, &scope)
            .await?
            .as_ref()
            != Some(&f.workspace)
        {
            return Err(StoreError::DelegationTransition);
        }
        let reference:Option<String>=sqlx::query_scalar("SELECT x.result_ref FROM delegated_result x JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegation_budget b USING(owner_id,run_id) WHERE x.owner_id=? AND x.run_id=? AND x.task_id=? AND x.session_id=? AND b.session_id=x.session_id AND x.result_hash=? AND x.model_hash=? AND x.patch_hash IS NULL AND b.workspace_id=? AND b.revision_id=? AND b.policy_hash=? AND t.spec_hash=? AND t.model_selector_hash=? AND t.grants_hash=?")
            .bind(&owner).bind(run.as_str()).bind(task).bind(session.as_str()).bind(expected.as_slice()).bind(result.model_hash.as_slice())
            .bind(&f.workspace.workspace_id).bind(&f.workspace.head.id).bind(f.policy_hash.as_slice()).bind(f.spec_hash.as_slice()).bind(f.model_selector_hash.as_slice()).bind(f.grants_hash.as_slice()).fetch_optional(&mut *tx).await?;
        let reference = reference.ok_or(StoreError::DelegationTransition)?;
        sqlx::query("INSERT INTO context_delegated_binding(owner_id,session_id,item_id,run_id,task_id,recorded_ms) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(session.as_str()).bind(item).bind(run.as_str()).bind(task).bind(int(now)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO context_item(owner_id,session_id,item_id,origin_ref,category,content_ref,content_hash,bytes,created_ms,confidentiality,critical) VALUES(?,?,?,?,'tool_result',?,?,?,?,'local_only',0)")
            .bind(&owner).bind(session.as_str()).bind(item).bind(task).bind(reference).bind(expected.as_slice()).bind(int(result.text().len() as u64)?).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
