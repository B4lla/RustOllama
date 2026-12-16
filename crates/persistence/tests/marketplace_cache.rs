#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_persistence::marketplace_cache::{Cache, Error, Kind};
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn hash(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
#[tokio::test]
async fn cache_persists_original_ttl_and_rejects_stale_generations() {
    let d = tempfile::tempdir().unwrap();
    let opts = SqliteConnectOptions::new()
        .filename(d.path().join("cache"))
        .create_if_missing(true);
    let mut c = Cache::create(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        [1; 32],
    )
    .await
    .unwrap();
    let raw = b"fixture";
    assert_eq!(
        c.put([1; 32], Kind::Models, 0, raw, hash(raw), 10, 100)
            .await
            .unwrap(),
        1
    );
    assert!(matches!(
        c.put([1; 32], Kind::Models, 0, raw, hash(raw), 10, 100)
            .await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        c.put([1; 32], Kind::Models, 1, raw, hash(raw), 10, 101)
            .await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        c.put(
            [1; 32],
            Kind::Models,
            1,
            b"changed",
            hash(b"changed"),
            10,
            100
        )
        .await,
        Err(Error::Stale)
    ));
    c.close().await.unwrap();
    let mut c = Cache::open(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        [1; 32],
    )
    .await
    .unwrap();
    let s = c.load([1; 32], Kind::Models).await.unwrap().unwrap();
    assert_eq!(s.bytes, raw);
    assert!(s.expired(100));
    assert_eq!(s.fetched_ms, 10);
    assert!(c.load([1; 32], Kind::Connectors).await.unwrap().is_none());
    assert!(matches!(
        c.load([2; 32], Kind::Models).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        c.put([1; 32], Kind::Models, 1, raw, [0; 32], 10, 100).await,
        Err(Error::Integrity)
    ));
}
#[tokio::test]
async fn refuses_nonempty_main_database_and_wrong_owner() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE state(x INTEGER)")
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        Cache::create(conn, [1; 32]).await,
        Err(Error::Invalid)
    ));
    let d = tempfile::tempdir().unwrap();
    let opts = SqliteConnectOptions::new()
        .filename(d.path().join("cache"))
        .create_if_missing(true);
    Cache::create(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        [1; 32],
    )
    .await
    .unwrap()
    .close()
    .await
    .unwrap();
    assert!(matches!(
        Cache::open(
            SqliteConnection::connect_with(&opts).await.unwrap(),
            [2; 32]
        )
        .await,
        Err(Error::Denied)
    ));
}
