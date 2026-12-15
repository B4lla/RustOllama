//! Trusted in-process storage only. The caller must obtain the UID from the OS,
//! never from a wire request, environment variable or model output.
use crate::{Instance, Result, StoreError};
use ai_domain::OwnerId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerSummary {
    pub runs: u64,
    pub interrupted: u64,
}

impl Instance {
    /// Explicit offline registration, one immutable principal per database.
    /// Exact repeats are idempotent; a different UID/owner never replaces it.
    /// This is not a grant to any arbitrary caller of a future IPC operation.
    pub async fn bind_local_owner(&self, uid: u32, owner: &OwnerId) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(include_str!("../queries/bind_local_owner.sql"))
            .bind(i64::from(uid))
            .bind(owner.as_str())
            .execute(&mut *tx)
            .await?;
        let actual: (i64, String) = sqlx::query_as(
            "SELECT linux_uid,owner_id FROM local_owner WHERE singleton=1",
        )
        .fetch_one(&mut *tx)
        .await?;
        if actual.0 != i64::from(uid) || actual.1 != owner.as_str() {
            return Err(StoreError::OwnerBinding);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Exact authenticated owner binding, for internal provider account
    /// operations. A caller must obtain uid independently from the OS.
    pub async fn local_owner_matches(&self, uid: u32, owner: &OwnerId) -> Result<bool> {
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_owner WHERE singleton=1 AND linux_uid=?1 AND owner_id=?2)")
            .bind(i64::from(uid)).bind(owner.as_str()).fetch_one(&self.pool).await?;
        Ok(exists == 1)
    }

    /// None means unbound or wrong principal. No owner claim or ID is accepted.
    /// The binding and count are read in one SQLite statement.
    pub async fn local_owner_summary(&self, uid: u32) -> Result<Option<OwnerSummary>> {
        let row: Option<(i64, i64)> = sqlx::query_as(include_str!("../queries/local_owner_summary.sql"))
            .bind(i64::from(uid))
            .fetch_optional(&self.pool)
            .await?;
        row.map(|(runs, interrupted)| {
            let runs = u64::try_from(runs).map_err(|_| StoreError::Integrity)?;
            let interrupted = u64::try_from(interrupted).map_err(|_| StoreError::Integrity)?;
            if interrupted > runs {
                return Err(StoreError::Integrity);
            }
            Ok(OwnerSummary { runs, interrupted })
        }).transpose()
    }
}
