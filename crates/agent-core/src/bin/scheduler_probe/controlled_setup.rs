use super::{
    File, Path, Read, Result, Root, Scope, digest, directory, error, output, private_file,
    sealed_result::{self, KeySpec},
};
use crate::scheduler::durable::{
    local_setup::{self, LocalSetup, Manage, SeriesSetup},
    sqlite::SqliteCheckpointStore,
    worker_protocol::WorkerJournal,
};
use sqlx::Connection;
pub(super) async fn setup(
    root: &Root,
    scope: &Scope,
    path: &Path,
    expected: Option<(u64, &str)>,
) -> Result<()> {
    if let Some((_, h)) = expected {
        digest(h)?;
    }
    directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(path)?;
    if m.len() == 0 || m.len() > 16384 {
        return Err("controlled setup size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(16385).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() {
        return Err("setup changed".into());
    }
    let s: LocalSetup = serde_json::from_slice(&raw)?;
    let mut conn = root.connect(false, expected.is_none()).await?;
    let review = local_setup::setup(
        SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?,
        scope,
        &s,
        expected,
    )
    .await
    .map_err(error)?;
    conn.close().await?;
    output(&review)
}
pub(super) async fn manage(
    root: &Root,
    scope: &Scope,
    path: &Path,
    series: bool,
    expected: Option<(u64, &str)>,
) -> Result<()> {
    if let Some((_, h)) = expected {
        digest(h)?;
    }
    directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(path)?;
    if m.len() == 0 || m.len() > 65536 {
        return Err("controlled management manifest size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(65537).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() {
        return Err("controlled manifest changed".into());
    }
    let mut conn = root.connect(false, expected.is_none()).await?;
    let store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    let review = if series {
        let s: SeriesSetup = serde_json::from_slice(&raw)?;
        local_setup::setup_series(store, scope, &s, expected)
            .await
            .map_err(error)?
    } else {
        let s: Manage = serde_json::from_slice(&raw)?;
        local_setup::manage(store, scope, &s, expected)
            .await
            .map_err(error)?
    };
    conn.close().await?;
    output(&review)
}
pub(super) async fn init_journal(
    root: &Root,
    scope: &Scope,
    path: &Path,
    spec: &KeySpec,
) -> Result<()> {
    let path = directory(path)?;
    if path.starts_with(&root.path) || root.path.starts_with(&path) {
        return Err("journal overlaps scheduler".into());
    }
    let mut conn = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut conn)
        .await
        .map_err(error)?;
    store.history(scope, 0, 1).await.map_err(error)?;
    drop(store);
    conn.close().await?;
    let key = sealed_result::key(spec, &[root.path.as_path(), path.as_path()])?;
    let _j = WorkerJournal::open(&path, scope, key, true).map_err(error)?;
    output(&serde_json::json!({"initialized":true,"journal":path,"key_sha256":spec.sha256}))
}
