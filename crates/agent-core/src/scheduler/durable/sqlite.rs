//! Explicit opt-in, dedicated disposable SQLite database, never product storage.
//! Caller owns the connection, filesystem permissions and close/reopen policy.
use super::{CheckpointStore, MAX_CHECKPOINT_BYTES, StoreFailure};
use sqlx::{Connection, SqliteConnection};

const APPLICATION_ID: i64 = 0x52534c42; // RSLB, laboratory format marker, not identity.
const SCHEMA: &str = include_str!("../../../../persistence/labs/f16/checkpoint.sql");
pub struct SqliteCheckpointStore<'a> { conn: &'a mut SqliteConnection }

impl<'a> SqliteCheckpointStore<'a> {
    /// Refuse a non-empty DB or any existing application/schema marker.
    pub async fn install(conn: &'a mut SqliteConnection) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(|_| StoreFailure::Unavailable)?;
        let app: i64 = sqlx::query_scalar("PRAGMA application_id").fetch_one(&mut *tx).await.map_err(|_| StoreFailure::Unavailable)?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *tx).await.map_err(|_| StoreFailure::Unavailable)?;
        let objects: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema").fetch_one(&mut *tx).await.map_err(|_| StoreFailure::Unavailable)?;
        if app != 0 || version != 0 || objects != 0 { return Err(StoreFailure::Invalid); }
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await.map_err(|_| StoreFailure::Unavailable)?;
        tx.commit().await.map_err(|_| StoreFailure::Unavailable)?;
        Ok(Self { conn })
    }

    /// Check the lab marker and allowlist. This does not authenticate the file
    /// or prove that its schema definition has not been tampered with.
    pub async fn open(conn: &'a mut SqliteConnection) -> Result<Self, StoreFailure> {
        let app: i64 = sqlx::query_scalar("PRAGMA application_id").fetch_one(&mut *conn).await.map_err(|_| StoreFailure::Unavailable)?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *conn).await.map_err(|_| StoreFailure::Unavailable)?;
        let objects: Vec<(String, String)> = sqlx::query_as("SELECT type,name FROM sqlite_schema ORDER BY type,name LIMIT 2")
            .fetch_all(&mut *conn).await.map_err(|_| StoreFailure::Unavailable)?;
        if app != APPLICATION_ID || version != 1 || objects != vec![("table".to_owned(), "scheduler_lab_checkpoint".to_owned())] {
            return Err(StoreFailure::Invalid);
        }
        sqlx::query("SELECT singleton,payload FROM scheduler_lab_checkpoint LIMIT 0")
            .execute(&mut *conn).await.map_err(|_| StoreFailure::Invalid)?;
        Ok(Self { conn })
    }
}
impl CheckpointStore for SqliteCheckpointStore<'_> {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        let row: Option<Option<Vec<u8>>> = sqlx::query_scalar(
            "SELECT CASE WHEN length(payload) BETWEEN 1 AND ? THEN payload ELSE NULL END FROM scheduler_lab_checkpoint WHERE singleton=1")
            .bind(MAX_CHECKPOINT_BYTES as i64).fetch_optional(&mut *self.conn).await.map_err(|_| StoreFailure::Unavailable)?;
        match row { None => Ok(None), Some(Some(bytes)) => Ok(Some(bytes)), Some(None) => Err(StoreFailure::Invalid) }
    }
    async fn compare_and_swap(&mut self, expected: Option<&[u8]>, replacement: &[u8]) -> Result<(), StoreFailure> {
        if replacement.is_empty() || replacement.len() > MAX_CHECKPOINT_BYTES
            || expected.is_some_and(|b| b.is_empty() || b.len() > MAX_CHECKPOINT_BYTES) {
            return Err(StoreFailure::Invalid);
        }
        // Single implicit transaction. SQLx/SQLite errors may be ambiguous,
        // and the scheduler will poison its state instead of retrying.
        let result = match expected {
            None => sqlx::query("INSERT INTO scheduler_lab_checkpoint VALUES(1,?) ON CONFLICT(singleton) DO NOTHING")
                .bind(replacement).execute(&mut *self.conn).await,
            Some(old) => sqlx::query("UPDATE scheduler_lab_checkpoint SET payload=? WHERE singleton=1 AND payload=?")
                .bind(replacement).bind(old).execute(&mut *self.conn).await,
        }.map_err(|_| StoreFailure::Unavailable)?;
        if result.rows_affected() != 1 { return Err(StoreFailure::Conflict); }
        Ok(())
    }
}
