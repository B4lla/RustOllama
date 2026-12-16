//! Read-only, generation-bounded projection of committed notification events.
//! This is not a delivery outbox, acknowledgement, or OS notification service.
use super::{
    SqliteCheckpointStore, StoreFailure, invalid, signed, unavailable, unsigned, verify_scope,
};
use crate::scheduler::presentation::Notice;
use ai_tool_broker::Scope;
use sqlx::Connection;

pub const MAX_NOTICE_GENERATIONS: u64 = 16;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeCount {
    pub generation: u64,
    pub notice: Notice,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeBatch {
    pub through_generation: u64,
    /// Advance even when no events matched. Persist only after the caller
    /// has handled this entire batch. Not a delivery receipt.
    pub scanned_through: u64,
    pub records: Vec<NoticeCount>,
}

impl SqliteCheckpointStore<'_> {
    /// Read exact-scope changes within a pinned committed prefix. Only an
    /// observed transition from a known previous nonterminal state qualifies.
    /// Baselines and first observations do not invent notifications.
    /// Generic counts intentionally omit job, account and prompt identities.
    pub async fn notice_batch(
        &mut self,
        scope: &Scope,
        after: u64,
        through: u64,
    ) -> Result<NoticeBatch, StoreFailure> {
        if through == 0 || after > through {
            return Err(StoreFailure::Invalid);
        }
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let (first, last): (i64, i64) =
            sqlx::query_as("SELECT min(generation),max(generation) FROM scheduler_lab_generation")
                .fetch_one(&mut *tx)
                .await
                .map_err(invalid)?;
        let first = unsigned(first)?;
        let last = unsigned(last)?;
        if through < first || through > last || (after != 0 && after < first) {
            return Err(StoreFailure::Invalid);
        }
        let start = after.max(first.saturating_sub(1));
        let end = start.saturating_add(MAX_NOTICE_GENERATIONS).min(through);
        // The job revision is immutable by the projection guard. Event rows
        // also retain heartbeat changes; only a changed state is eligible.
        let rows: Vec<(i64, String, i64)> = sqlx::query_as(
            "WITH candidates AS (
                SELECT e.generation,e.state,
                    (SELECT p.state FROM scheduler_lab_occurrence_event p
                     WHERE p.job_id=e.job_id AND p.due_ms=e.due_ms
                       AND p.generation<e.generation
                     ORDER BY p.generation DESC LIMIT 1) AS previous
                FROM scheduler_lab_occurrence_event e
                JOIN scheduler_lab_generation g USING(generation)
                JOIN scheduler_lab_job j ON j.job_id=e.job_id
                JOIN scheduler_lab_revision r ON r.job_id=j.job_id AND r.revision=j.revision
                WHERE e.generation>?1 AND e.generation<=?2
                  AND g.source<>'baseline'
                  AND json_type(r.configuration,'$.notify_local')='true'
                  AND e.state IN ('Succeeded','Failed','Skipped','Expired','Cancelled','Unknown')
             )
             SELECT generation,state,count(*) FROM candidates
             WHERE previous IS NOT NULL AND previous<>state
               AND previous NOT IN ('Succeeded','Failed','Skipped','Expired','Cancelled')
             GROUP BY generation,state ORDER BY generation,state",
        )
        .bind(signed(start)?)
        .bind(signed(end)?)
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?;
        let mut records = Vec::with_capacity(rows.len());
        for (generation, state, count) in rows {
            let notice = match state.as_str() {
                "Succeeded" => Notice::Completed,
                "Failed" => Notice::Failed,
                "Skipped" => Notice::Skipped,
                "Expired" => Notice::Expired,
                "Cancelled" => Notice::Cancelled,
                "Unknown" => Notice::NeedsReview,
                _ => return Err(StoreFailure::Invalid),
            };
            let generation = unsigned(generation)?;
            let count = unsigned(count)?;
            if generation <= start || generation > end || count == 0 || count > 128 * 128 {
                return Err(StoreFailure::Invalid);
            }
            records.push(NoticeCount {
                generation,
                notice,
                count,
            });
        }
        if records.len() > (MAX_NOTICE_GENERATIONS as usize) * 6 {
            return Err(StoreFailure::Invalid);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(NoticeBatch {
            through_generation: through,
            scanned_through: end,
            records,
        })
    }
}

impl SqliteCheckpointStore<'_> {
    /// Digest of an existing committed generation; no inferred identity.
    pub(super) async fn notice_anchor(
        &mut self,
        scope: &Scope,
        at: Option<u64>,
    ) -> Result<(u64, [u8; 32]), StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let row: (i64, Vec<u8>) = match at {
            Some(g) => sqlx::query_as("SELECT generation,digest FROM scheduler_lab_generation WHERE generation=?")
                .bind(signed(g)?).fetch_optional(&mut *tx).await.map_err(unavailable)?
                .ok_or(StoreFailure::Invalid)?,
            None => sqlx::query_as("SELECT generation,digest FROM scheduler_lab_generation ORDER BY generation DESC LIMIT 1")
                .fetch_one(&mut *tx).await.map_err(unavailable)?,
        };
        let result = (
            unsigned(row.0)?,
            row.1.try_into().map_err(|_| StoreFailure::Invalid)?,
        );
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}
