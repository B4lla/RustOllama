//! Rebuildable marketplace cache, never an authority for credentials,
//! connection state, installed packages, permissions or settings.
//! Caller supplies dedicated private SQLite connection (not state.sqlite3).
use sha2::{Digest, Sha256};
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};
const MAX_BLOB: usize = 6 * 1024 * 1024;
const MAX_TTL: u64 = 30 * 24 * 60 * 60 * 1000;
const SCHEMA: &str = include_str!("marketplace_cache.sql");
pub type Hash = [u8; 32];
#[derive(Debug)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Integrity,
    Unsupported,
    Sql(sqlx::Error),
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Sql(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Connectors,
    Models,
    ModelMarks,
}
impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Connectors => "connectors",
            Self::Models => "models",
            Self::ModelMarks => "model_marks",
        }
    }
}
/// Bytes intentionally not Debug. Only sanitized typed metadata belongs here.
pub struct Snapshot {
    pub generation: u64,
    pub fetched_ms: u64,
    pub expires_ms: u64,
    pub hash: Hash,
    pub bytes: Vec<u8>,
}
impl Snapshot {
    pub fn expired(&self, now: u64) -> bool {
        now >= self.expires_ms
    }
}
pub struct Cache {
    conn: SqliteConnection,
    owner: Hash,
}
pub fn payload_digest(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn digest(b: &[u8]) -> Hash {
    payload_digest(b)
}
fn integer(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Capacity)
}
fn count(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| Error::Integrity)
}
async fn binding(tx: &mut Transaction<'_, Sqlite>, owner: Hash) -> Result<()> {
    let rows: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version,owner FROM f17_cache_meta LIMIT 2")
            .fetch_all(&mut **tx)
            .await?;
    match rows.as_slice() {
        [(1, o)] if o.as_slice() == owner => Ok(()),
        [(1, _)] => Err(Error::Denied),
        [(_, _)] => Err(Error::Unsupported),
        _ => Err(Error::Integrity),
    }
}
impl Cache {
    pub async fn create(mut conn: SqliteConnection, owner: Hash) -> Result<Self> {
        if owner == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut tx = conn.begin().await?;
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'")
                .fetch_one(&mut *tx)
                .await?;
        if n != 0 {
            return Err(Error::Invalid);
        }
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO f17_cache_meta(singleton,version,owner) VALUES(1,1,?)")
            .bind(owner.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Self { conn, owner })
    }
    pub async fn open(mut conn: SqliteConnection, owner: Hash) -> Result<Self> {
        if owner == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut tx = conn.begin().await?;
        binding(&mut tx, owner).await?;
        tx.commit().await?;
        Ok(Self { conn, owner })
    }
    pub async fn close(self) -> Result<()> {
        self.conn.close().await?;
        Ok(())
    }
    pub async fn load(&mut self, owner: Hash, kind: Kind) -> Result<Option<Snapshot>> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        binding(&mut tx, owner).await?;
        // Bound before allocating the payload; refuse corrupted lengths.
        let row:Option<(i64,i64,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT generation,fetched_ms,expires_ms,digest,length(payload) FROM f17_cache WHERE kind=?")
            .bind(kind.key()).fetch_optional(&mut *tx).await?;
        let Some((g, f, e, h, n)) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        if n <= 0 || n > MAX_BLOB as i64 {
            return Err(Error::Integrity);
        }
        let bytes: Vec<u8> = sqlx::query_scalar("SELECT payload FROM f17_cache WHERE kind=?")
            .bind(kind.key())
            .fetch_one(&mut *tx)
            .await?;
        let hash: Hash = h.try_into().map_err(|_| Error::Integrity)?;
        if bytes.len() as i64 != n || digest(&bytes) != hash {
            return Err(Error::Integrity);
        }
        let (generation, fetched_ms, expires_ms) = (count(g)?, count(f)?, count(e)?);
        if generation == 0
            || expires_ms
                .checked_sub(fetched_ms)
                .is_none_or(|d| d == 0 || d > MAX_TTL)
        {
            return Err(Error::Integrity);
        }
        tx.commit().await?;
        Ok(Some(Snapshot {
            generation,
            fetched_ms,
            expires_ms,
            hash,
            bytes,
        }))
    }
    /// Optimistic generation check. 0 creates only if no prior record.
    /// Preserve original acquisition time and expiry across restart.
    pub async fn put(
        &mut self,
        owner: Hash,
        kind: Kind,
        expected: u64,
        bytes: &[u8],
        hash: Hash,
        fetched_ms: u64,
        expires_ms: u64,
    ) -> Result<u64> {
        if owner != self.owner {
            return Err(Error::Denied);
        }
        if bytes.is_empty() || bytes.len() > MAX_BLOB {
            return Err(Error::Capacity);
        }
        if digest(bytes) != hash {
            return Err(Error::Integrity);
        }
        if expires_ms
            .checked_sub(fetched_ms)
            .is_none_or(|d| d == 0 || d > MAX_TTL)
        {
            return Err(Error::Invalid);
        }
        let mut tx = self.conn.begin().await?;
        binding(&mut tx, owner).await?;
        let prior: Option<(i64, i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT generation,fetched_ms,expires_ms,digest FROM f17_cache WHERE kind=?",
        )
        .bind(kind.key())
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((g, f, e, d)) = prior {
            if count(g)? != expected || fetched_ms < count(f)? {
                return Err(Error::Stale);
            }
            // Replaying the same acquisition must not extend freshness.
            // New content or TTL needs a distinct acquisition time.
            if fetched_ms == count(f)? && (d.as_slice() != hash || expires_ms != count(e)?) {
                return Err(Error::Stale);
            }
        } else if expected != 0 {
            return Err(Error::Stale);
        }
        let next = expected.checked_add(1).ok_or(Error::Capacity)?;
        sqlx::query("INSERT INTO f17_cache(kind,generation,fetched_ms,expires_ms,digest,payload) VALUES(?,?,?,?,?,?) ON CONFLICT(kind) DO UPDATE SET generation=excluded.generation,fetched_ms=excluded.fetched_ms,expires_ms=excluded.expires_ms,digest=excluded.digest,payload=excluded.payload")
            .bind(kind.key()).bind(integer(next)?).bind(integer(fetched_ms)?).bind(integer(expires_ms)?).bind(hash.as_slice()).bind(bytes).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(next)
    }
}
