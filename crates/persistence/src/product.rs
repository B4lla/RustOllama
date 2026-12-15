//! Persistent global product preference. Operational activation is a separate,
//! currently unavailable action; no OS service or connection is created here.
use crate::{Instance, Result, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductPreferences {
    pub autostart_requested: bool,
}

async fn owner_schema_present(conn:&mut sqlx::SqliteConnection)->Result<bool>{
    let objects:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('owner_maintenance_settings','owner_maintenance_settings_insert_guard','owner_maintenance_settings_update_guard','owner_maintenance_settings_delete_guard')")
        .fetch_one(conn).await?;
    Ok(objects!=0)
}
impl Instance {
    /// Any staged object fences the old singleton, including a partial
    /// migration. This does not imply the owner schema is usable.
    pub async fn owner_maintenance_schema_present(&self)->Result<bool>{
        let mut tx=self.pool.begin().await?;
        let present=owner_schema_present(&mut tx).await?;
        tx.commit().await?;
        Ok(present)
    }
    /// Legacy-only reader. An owner-scoped setting requires authentication;
    /// do not expose the stale singleton as the current effective value.
    pub async fn product_preferences(&self) -> Result<ProductPreferences> {
        let mut tx=self.pool.begin().await?;
        if owner_schema_present(&mut tx).await?{return Err(StoreError::Integrity);}
        let values: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT singleton,autostart_requested FROM product_preference LIMIT 2",
        ).fetch_all(&mut *tx).await?;
        let autostart_requested=match values.as_slice() {
            [(1, 0)] => false,
            [(1, 1)] => true,
            _ => return Err(StoreError::Integrity),
        };
        tx.commit().await?;
        Ok(ProductPreferences{autostart_requested})
    }

    pub async fn set_autostart_preference(&self, requested: bool) -> Result<()> {
        let mut tx=self.pool.begin().await?;
        // Never allow the obsolete singleton writer once any part of the
        // owner-wide maintenance schema has been installed. A partial
        // schema also fails closed; no implicit downgrade/migration.
        if owner_schema_present(&mut tx).await?{return Err(StoreError::Integrity);}
        let result = sqlx::query("UPDATE product_preference SET autostart_requested=? WHERE singleton=1")
            .bind(if requested { 1_i64 } else { 0_i64 }).execute(&mut *tx).await?;
        if result.rows_affected() != 1 { return Err(StoreError::Integrity); }
        tx.commit().await?;
        Ok(())
    }
}
