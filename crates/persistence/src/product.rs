//! Persistent global product preference. Operational activation is a separate,
//! currently unavailable action; no OS service or connection is created here.
use crate::{Instance, Result, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductPreferences {
    pub autostart_requested: bool,
}

impl Instance {
    pub async fn product_preferences(&self) -> Result<ProductPreferences> {
        let values: Vec<(i64, i64)> =
            sqlx::query_as("SELECT singleton,autostart_requested FROM product_preference LIMIT 2")
                .fetch_all(&self.pool)
                .await?;
        match values.as_slice() {
            [(1, 0)] => Ok(ProductPreferences {
                autostart_requested: false,
            }),
            [(1, 1)] => Ok(ProductPreferences {
                autostart_requested: true,
            }),
            _ => Err(StoreError::Integrity),
        }
    }

    pub async fn set_autostart_preference(&self, requested: bool) -> Result<()> {
        let result =
            sqlx::query("UPDATE product_preference SET autostart_requested=? WHERE singleton=1")
                .bind(if requested { 1_i64 } else { 0_i64 })
                .execute(&self.pool)
                .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Integrity);
        }
        Ok(())
    }
}
