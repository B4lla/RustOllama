//! Exact contiguous history substitution for the persistent writer.
//! Same transaction as the revision, receipt and reviewed change.
use crate::cas_metadata::valid_id;
use crate::{ContextMember, Result, StoreError};
use ai_domain::SessionId;
use sqlx::{Sqlite, Transaction};

pub(super) async fn check_compaction_shape(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    before: i64,
    after: &[ContextMember],
) -> Result<()> {
    let rows:Vec<(i64,String,i64,String,i64)>=sqlx::query_as("SELECT m.ordinal,m.item_id,m.pinned,i.category,i.critical FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? ORDER BY m.ordinal LIMIT 513")
        .bind(owner).bind(session.as_str()).bind(before).fetch_all(&mut **tx).await?;
    if rows.len() > 512
        || rows
            .iter()
            .enumerate()
            .any(|(n, (ordinal, id, pin, _, critical))| {
                *ordinal != n as i64 + 1
                    || !valid_id(id)
                    || !matches!(*pin, 0 | 1)
                    || !matches!(*critical, 0 | 1)
            })
    {
        return Err(StoreError::Integrity);
    }
    let same = |old: &(i64, String, i64, String, i64), new: &ContextMember| {
        old.1 == new.id && (old.2 == 1) == new.pinned
    };
    let start = rows
        .iter()
        .zip(after)
        .take_while(|(old, new)| same(old, new))
        .count();
    let replacement = after.get(start).ok_or(StoreError::ContextTransition)?;
    if replacement.pinned || rows.iter().any(|r| r.1 == replacement.id) {
        return Err(StoreError::ContextTransition);
    }
    let summary:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_item WHERE owner_id=? AND session_id=? AND item_id=? AND category='summary' AND critical=0)")
        .bind(owner).bind(session.as_str()).bind(&replacement.id).fetch_one(&mut **tx).await?;
    if summary != 1 {
        return Err(StoreError::ContextTransition);
    }
    let sources:Vec<(i64,String)>=sqlx::query_as("SELECT ordinal,source_id FROM context_summary_source WHERE owner_id=? AND session_id=? AND summary_id=? ORDER BY ordinal LIMIT 129")
        .bind(owner).bind(session.as_str()).bind(&replacement.id).fetch_all(&mut **tx).await?;
    if sources.is_empty() || sources.len() > 128 {
        return Err(StoreError::ContextTransition);
    }
    let end = start
        .checked_add(sources.len())
        .ok_or(StoreError::IntegerRange)?;
    let removed = rows.get(start..end).ok_or(StoreError::ContextTransition)?;
    if removed
        .iter()
        .zip(sources.iter())
        .enumerate()
        .any(|(n, (r, (ordinal, id)))| {
            *ordinal != n as i64 + 1 || r.1 != *id || r.2 != 0 || r.3 != "history" || r.4 != 0
        })
    {
        return Err(StoreError::ContextTransition);
    }
    let tail = rows.get(end..).ok_or(StoreError::ContextTransition)?;
    let new_tail = after
        .get(start + 1..)
        .ok_or(StoreError::ContextTransition)?;
    if tail.len() != new_tail.len() || !tail.iter().zip(new_tail).all(|(old, new)| same(old, new)) {
        return Err(StoreError::ContextTransition);
    }
    Ok(())
}
