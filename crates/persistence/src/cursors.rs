//! Durable per-client acknowledgements for the existing journal. Trusted local
//! callers only: IDs do not authenticate the caller. No delivery side effect.
use crate::{EventRecord, Instance, Result, StoreError};
use ai_domain::{ClientId, OwnerId, RunId};

impl Instance {
    pub async fn cursor(&self, owner: &OwnerId, run: &RunId, client: &ClientId) -> Result<u64> {
        let row: Option<i64> = sqlx::query_scalar(
            "SELECT last_seq FROM event_cursor WHERE owner_id=? AND run_id=? AND client_id=?",
        )
        .bind(owner.as_str())
        .bind(run.as_str())
        .bind(client.as_str())
        .fetch_optional(&self.pool)
        .await?;
        u64::try_from(row.unwrap_or(0)).map_err(|_| StoreError::Integrity)
    }

    /// Reads without acknowledging; reconnect after a failed delivery can replay.
    pub async fn replay_for(
        &self,
        owner: &OwnerId,
        run: &RunId,
        client: &ClientId,
        limit: u32,
    ) -> Result<Vec<EventRecord>> {
        let last = self.cursor(owner, run, client).await?;
        self.events_after(owner, run, last, limit).await
    }

    /// One event at a time; retries of the last committed ACK are idempotent.
    /// Reject skipped, stale, cross-owner, nonexistent and unsupported events.
    pub async fn acknowledge(
        &self,
        owner: &OwnerId,
        run: &RunId,
        client: &ClientId,
        seq: u64,
    ) -> Result<()> {
        let seq = i64::try_from(seq).map_err(|_| StoreError::IntegerRange)?;
        if seq == 0 {
            return Err(StoreError::InvalidEvent);
        }
        let mut tx = self.pool.begin().await?;
        let prior: Option<i64> = sqlx::query_scalar(
            "SELECT last_seq FROM event_cursor WHERE owner_id=? AND run_id=? AND client_id=?",
        )
        .bind(owner.as_str())
        .bind(run.as_str())
        .bind(client.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        let last = prior.unwrap_or(0);
        if last != seq && last.checked_add(1) != Some(seq) {
            return Err(StoreError::InvalidEvent);
        }
        let exists: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_event WHERE owner_id=? AND run_id=? AND seq=? AND version_major=1 AND version_minor=0",
        ).bind(owner.as_str()).bind(run.as_str()).bind(seq).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::InvalidEvent);
        }
        if last != seq {
            let change = sqlx::query(include_str!("../queries/ack_event.sql"))
                .bind(owner.as_str())
                .bind(run.as_str())
                .bind(client.as_str())
                .bind(seq)
                .execute(&mut *tx)
                .await?;
            if change.rows_affected() != 1 {
                return Err(StoreError::InvalidEvent);
            }
        }
        tx.commit().await?;
        Ok(())
    }
}
