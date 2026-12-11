//! Local principal-scoped journal metadata. Client IDs are consumer labels,
//! not independent app identities. No remote grants or payload access.
use crate::{Instance, Result, StoreError};
use ai_domain::{ClientId, RunId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayMetadata {
    pub acknowledged: u64,
    pub next: Option<ReplayEvent>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayEvent {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub state: String,
}

type ReplayRow = (
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
);

impl Instance {
    /// Offline administration only. Caller obtains UID from OS. A revoked
    /// label is never reactivated; a new label requires explicit registration.
    pub async fn grant_replay(&self, uid: u32, run: &RunId, client: &ClientId) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(include_str!("../queries/grant_replay.sql"))
            .bind(client.as_str())
            .bind(i64::from(uid))
            .bind(run.as_str())
            .execute(&mut *tx)
            .await?;
        let active: Option<i64> = sqlx::query_scalar(
            "SELECT g.revoked FROM replay_grant g JOIN local_owner l ON l.owner_id=g.owner_id WHERE l.singleton=1 AND l.linux_uid=? AND g.run_id=? AND g.client_id=?")
            .bind(i64::from(uid)).bind(run.as_str()).bind(client.as_str()).fetch_optional(&mut *tx).await?;
        if active != Some(0) {
            return Err(StoreError::ReplayGrant);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Revocation retains the cursor and tombstone; exact retries are safe.
    pub async fn revoke_replay(&self, uid: u32, run: &RunId, client: &ClientId) -> Result<()> {
        let result = sqlx::query(include_str!("../queries/revoke_replay.sql"))
            .bind(run.as_str())
            .bind(client.as_str())
            .bind(i64::from(uid))
            .execute(&self.pool)
            .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::ReplayGrant);
        }
        Ok(())
    }

    /// Offline ACK under the same explicit grant. The existing journal ACK
    /// remains a trusted maintenance API; no wire ACK is exposed.
    pub async fn acknowledge_local_replay(
        &self,
        uid: u32,
        run: &RunId,
        client: &ClientId,
        seq: u64,
    ) -> Result<()> {
        let seq = i64::try_from(seq).map_err(|_| StoreError::IntegerRange)?;
        if seq == 0 {
            return Err(StoreError::InvalidEvent);
        }
        let mut tx = self.pool.begin().await?;
        let binding: Option<(String, i64)> =
            sqlx::query_as(include_str!("../queries/replay_ack_binding.sql"))
                .bind(i64::from(uid))
                .bind(run.as_str())
                .bind(client.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        let (owner, last) = binding.ok_or(StoreError::ReplayGrant)?;
        if last != seq && last.checked_add(1) != Some(seq) {
            return Err(StoreError::InvalidEvent);
        }
        let exists: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_event WHERE owner_id=? AND run_id=? AND seq=? AND version_major=1 AND version_minor=0")
            .bind(&owner).bind(run.as_str()).bind(seq).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::InvalidEvent);
        }
        if last != seq {
            let change = sqlx::query(include_str!("../queries/ack_event.sql"))
                .bind(&owner)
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

    /// Authorization, cursor and next event are read in one SQLite statement.
    /// No grant, wrong UID and unknown run all return None. Reading never ACKs.
    pub async fn replay_next_local(
        &self,
        uid: u32,
        run: &RunId,
        client: &ClientId,
    ) -> Result<Option<ReplayMetadata>> {
        let row: Option<ReplayRow> = sqlx::query_as(include_str!("../queries/replay_next.sql"))
            .bind(i64::from(uid))
            .bind(run.as_str())
            .bind(client.as_str())
            .fetch_optional(&self.pool)
            .await?;
        row.map(|(ack, last, seq, timestamp, state, major, minor)| {
            let acknowledged = u64::try_from(ack).map_err(|_| StoreError::Integrity)?;
            if last <= 0 || ack > last {
                return Err(StoreError::Integrity);
            }
            let next = match (seq, timestamp, state, major, minor) {
                (None, None, None, None, None) if ack == last => None,
                (Some(seq), Some(timestamp), Some(state), Some(1), Some(0))
                    if ack.checked_add(1) == Some(seq)
                        && seq <= last
                        && timestamp >= 0
                        && matches!(
                            state.as_str(),
                            "queued"
                                | "preparing"
                                | "model"
                                | "tool_request"
                                | "approval"
                                | "running_tool"
                                | "completed"
                                | "failed"
                                | "cancelled"
                                | "interrupted"
                        ) =>
                {
                    Some(ReplayEvent {
                        sequence: u64::try_from(seq).map_err(|_| StoreError::Integrity)?,
                        timestamp_ms: u64::try_from(timestamp)
                            .map_err(|_| StoreError::Integrity)?,
                        state,
                    })
                }
                _ => return Err(StoreError::Integrity),
            };
            Ok(ReplayMetadata { acknowledged, next })
        })
        .transpose()
    }
}
