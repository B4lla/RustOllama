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

/// Identity verified by the trusted local daemon. Not a credential, nor
/// an IPC input. Windows uses a SID-derived owner, never a fabricated UID.
/// Linux APIs retain their existing contract.
#[derive(Clone, Copy)]
pub enum ProviderPrincipal<'a> {
    Linux(u32),
    Windows(&'a OwnerId),
}
fn windows_owner(owner: &OwnerId) -> bool {
    owner.as_str().strip_prefix("win-").is_some_and(|s| s.len()==64
        && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}
impl ProviderPrincipal<'_> {
    pub(crate) async fn matches(self, conn: &mut sqlx::SqliteConnection, owner: &OwnerId) -> Result<bool> {
        let exists: i64 = match self {
            Self::Linux(uid) => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM local_owner WHERE singleton=1 AND linux_uid=?1 AND owner_id=?2)")
                .bind(i64::from(uid)).bind(owner.as_str()).fetch_one(&mut *conn).await?,
            Self::Windows(sid_owner) => {
                if sid_owner!=owner || !windows_owner(owner) { return Ok(false); }
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner_windows WHERE singleton=1 AND owner_id=?1)
                    AND NOT EXISTS(SELECT 1 FROM local_owner)")
                    .bind(owner.as_str()).fetch_one(&mut *conn).await?
            }
        };
        Ok(exists==1)
    }
}
impl Instance {
    /// F01 owns the migration. Missing table is a hard startup blocker;
    /// this route never creates a shadow identity table or rewrites UID.
    pub async fn windows_provider_schema_ready(&self) -> Result<bool> {
        let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN
            ('local_owner_windows','credential_authority','credential_registry')").fetch_one(&self.pool).await?;
        Ok(n==3)
    }
    /// Explicit initial binding by the local SID authority, no adoption of
    /// existing Linux data, transcripts or credential journals. Exact
    /// repeat is idempotent. Runtime reopen never calls this method.
    pub async fn bind_windows_provider_owner(&self, owner:&OwnerId, confirmed:bool) -> Result<()> {
        if !confirmed || !windows_owner(owner) || !self.windows_provider_schema_ready().await? {
            return Err(StoreError::OwnerBinding);
        }
        let mut tx=self.pool.begin().await?;
        if ProviderPrincipal::Windows(owner).matches(&mut *tx,owner).await? { tx.commit().await?; return Ok(()); }
        let fresh:i64=sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM local_owner)
            AND NOT EXISTS(SELECT 1 FROM local_owner_windows)
            AND NOT EXISTS(SELECT 1 FROM run)
            AND NOT EXISTS(SELECT 1 FROM conversation)
            AND NOT EXISTS(SELECT 1 FROM owner_project)
            AND NOT EXISTS(SELECT 1 FROM credential_registry)
            AND NOT EXISTS(SELECT 1 FROM credential_authority)").fetch_one(&mut *tx).await?;
        if fresh!=1 { return Err(StoreError::OwnerBinding); }
        sqlx::query("INSERT INTO local_owner_windows(singleton,owner_id) VALUES(1,?1)")
            .bind(owner.as_str()).execute(&mut *tx).await?;
        if !ProviderPrincipal::Windows(owner).matches(&mut *tx,owner).await? {return Err(StoreError::OwnerBinding);}
        tx.commit().await?;
        Ok(())
    }
    pub async fn provider_owner_matches(&self, principal:ProviderPrincipal<'_>, owner:&OwnerId)->Result<bool>{
        let mut conn=self.pool.acquire().await?;
        principal.matches(&mut *conn,owner).await
    }
}
