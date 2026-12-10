//! Offline, exact recovery of one interrupted fixed integrity check.
use crate::{Instance, Result, StoreError};
use ai_domain::JobId;
use sqlx::SqliteConnection;

/// Projection and journal position reviewed by the local operator. This is
/// neither an authorization token nor evidence that a check ran successfully.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRecoveryPreview {
    pub job: JobId,
    pub started_ms: u64,
    pub updated_ms: u64,
    pub history_seq: u64,
}

/// Committed transition to unknown. Time is the durable projection time, which
/// never goes backwards even when recovery follows a wall-clock correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckRecoveryReceipt {
    pub history_seq: u64,
    pub recorded_ms: u64,
}

async fn recovery_preview(
    conn: &mut SqliteConnection,
    id: &JobId,
) -> Result<Option<CheckRecoveryPreview>> {
    let row: Option<(Option<i64>, i64, Option<i64>, i64)> =
        sqlx::query_as(include_str!("../queries/preview_check_recovery.sql"))
            .bind(id.as_str())
            .fetch_optional(conn)
            .await?;
    let Some((Some(started), updated, Some(seq @ 1..=2), 0)) = row else {
        return if row.is_some() {
            Err(StoreError::Integrity)
        } else {
            Ok(None)
        };
    };
    Ok(Some(CheckRecoveryPreview {
        job: id.clone(),
        started_ms: u64::try_from(started).map_err(|_| StoreError::Integrity)?,
        updated_ms: u64::try_from(updated).map_err(|_| StoreError::Integrity)?,
        history_seq: u64::try_from(seq).map_err(|_| StoreError::Integrity)?,
    }))
}

impl Instance {
    /// Observe one running job under the instance lease without changing it.
    pub async fn preview_check_recovery(&self, id: &JobId) -> Result<Option<CheckRecoveryPreview>> {
        let mut conn = self.pool.acquire().await?;
        recovery_preview(&mut conn, id).await
    }

    /// Mark only the exact reviewed job unknown. This does not start or replay
    /// any work. The projection and the journal transition commit together.
    pub async fn recover_check_job_exact(
        &mut self,
        expected: &CheckRecoveryPreview,
        at_ms: u64,
    ) -> Result<CheckRecoveryReceipt> {
        let at = i64::try_from(at_ms).map_err(|_| StoreError::IntegerRange)?;
        let mut tx = self.pool.begin().await?;
        let current = recovery_preview(&mut tx, &expected.job).await?;
        if current.as_ref() != Some(expected) {
            return Err(StoreError::CheckRecoveryStale);
        }
        let started = i64::try_from(expected.started_ms).map_err(|_| StoreError::Integrity)?;
        let updated = i64::try_from(expected.updated_ms).map_err(|_| StoreError::Integrity)?;
        let seq = i64::try_from(expected.history_seq).map_err(|_| StoreError::Integrity)?;
        let changed = sqlx::query(include_str!("../queries/recover_check_job_exact.sql"))
            .bind(at)
            .bind(expected.job.as_str())
            .bind(started)
            .bind(updated)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
        if changed.rows_affected() != 1 {
            return Err(StoreError::CheckRecoveryStale);
        }
        let recorded_ms: Option<i64> =
            sqlx::query_scalar(include_str!("../queries/read_check_recovery_receipt.sql"))
                .bind(expected.job.as_str())
                .bind(seq + 1)
                .bind(started)
                .fetch_optional(&mut *tx)
                .await?;
        if recorded_ms != Some(at.max(updated)) {
            return Err(StoreError::Integrity);
        }
        let receipt = CheckRecoveryReceipt {
            history_seq: expected.history_seq + 1,
            recorded_ms: at_ms.max(expected.updated_ms),
        };
        tx.commit().await?;
        Ok(receipt)
    }
}
