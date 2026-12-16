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
        // Never attach a Linux binding to an already initialized,
        // previously unbound OS credential authority. In particular a
        // Windows SID-owned F18 database must not be adopted via a UID.
        let incompatible: i64 = sqlx::query_scalar(
            "SELECT NOT EXISTS(SELECT 1 FROM local_owner) AND (EXISTS(SELECT 1 FROM credential_authority) OR EXISTS(SELECT 1 FROM credential_registry))"
        ).fetch_one(&mut *tx).await?;
        if incompatible != 0 { return Err(StoreError::OwnerBinding); }
        sqlx::query(include_str!("../queries/bind_local_owner.sql"))
            .bind(i64::from(uid))
            .bind(owner.as_str())
            .execute(&mut *tx)
            .await?;
        let actual: (i64, String) =
            sqlx::query_as("SELECT linux_uid,owner_id FROM local_owner WHERE singleton=1")
                .fetch_one(&mut *tx)
                .await?;
        if actual.0 != i64::from(uid) || actual.1 != owner.as_str() {
            return Err(StoreError::OwnerBinding);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Resolve the immutable owner from a trusted OS UID. Not a grant.
    pub async fn local_owner_id(&self, uid: u32) -> Result<Option<OwnerId>> {
        let value: Option<String> = sqlx::query_scalar(
            "SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?",
        )
        .bind(i64::from(uid))
        .fetch_optional(&self.pool)
        .await?;
        value
            .map(|id| OwnerId::parse(&id).map_err(|_| StoreError::Integrity))
            .transpose()
    }

    /// None means unbound or wrong principal. No owner claim or ID is accepted.
    /// The binding and count are read in one SQLite statement.
    pub async fn local_owner_summary(&self, uid: u32) -> Result<Option<OwnerSummary>> {
        let row: Option<(i64, i64)> =
            sqlx::query_as(include_str!("../queries/local_owner_summary.sql"))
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
        })
        .transpose()
    }
}

#[cfg(all(windows,feature="credential-windows"))]
impl Instance {
    /// Immutable SID binding. The trusted local host must retain the
    /// verified suspended broker and explicit confirmation. No UID alias.
    pub async fn bind_windows_owner(&self,confirmed:bool)->Result<OwnerId>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        if !confirmed{return Err(StoreError::OwnerBinding);}
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let mut tx=self.pool.begin().await?;
        let existing:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_windows_owner WHERE singleton=1").fetch_optional(&mut *tx).await?;
        let incompatible:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner) OR EXISTS(SELECT 1 FROM credential_registry WHERE owner_id<>?) OR EXISTS(SELECT 1 FROM credential_authority WHERE owner_id<>?)")
            .bind(p.owner().as_str()).bind(p.owner().as_str()).fetch_one(&mut *tx).await?;
        if incompatible!=0{return Err(StoreError::OwnerBinding);}
        match existing{
            Some(id) if id==p.owner().as_str()=>{},
            Some(_)=>return Err(StoreError::OwnerBinding),
            None=>{
                sqlx::query("INSERT INTO local_windows_owner(singleton,owner_id) VALUES(1,?)")
                    .bind(p.owner().as_str()).execute(&mut *tx).await?;
            }
        }
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        tx.commit().await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(p.owner().clone())
    }
    pub async fn windows_owner_id(&self)->Result<Option<OwnerId>>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let row:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_windows_owner WHERE singleton=1").fetch_optional(&self.pool).await?;
        if row.as_deref().is_some_and(|id|id!=p.owner().as_str()){return Err(StoreError::OwnerBinding);}
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(row.map(|_|p.owner().clone()))
    }
}
