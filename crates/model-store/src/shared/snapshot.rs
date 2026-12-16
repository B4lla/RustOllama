//! Durable exact-scope snapshot of explicitly reviewed live references.
//! A released snapshot is historical evidence, not a restorable lease.
use super::{
    Error, MAX_PAGE, MAX_ROWS, Namespace, Payload, RefKey, Result, Scope, SharedCas, db, digest,
    number, unsigned,
};
use crate::{copy_hash, existing, require_id};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use std::{collections::BTreeSet, fs::File, io};

const MAX_SNAPSHOTS: i64 = 4096;
const MAX_MEMBERS: usize = 256;
const MAX_RECORD: usize = 256 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotItem {
    pub key: RefKey,
    pub payload: Payload,
    pub created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPlan {
    pub scope_sha256: String,
    pub label: String,
    pub created_ms: u64,
    pub items: Vec<SnapshotItem>,
    pub snapshot_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub plan: SnapshotPlan,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SnapshotPage {
    pub snapshots: Vec<Snapshot>,
    pub next: Option<String>,
}
fn hash(p: &SnapshotPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-snapshot-v1",
        &p.scope_sha256,
        &p.label,
        p.created_ms,
        &p.items,
    ))?))
}
fn validate(scope: &str, p: &SnapshotPlan) -> Result<()> {
    if p.scope_sha256 != digest(scope.as_bytes())
        || p.snapshot_id != hash(p)?
        || p.label.is_empty()
        || p.label.len() > 128
        || p.label.chars().any(char::is_control)
        || p.items.is_empty()
        || p.items.len() > MAX_MEMBERS
    {
        return Err(Error::Integrity);
    }
    number(p.created_ms)?;
    let mut previous: Option<(&str, &str)> = None;
    for i in &p.items {
        i.key.validate()?;
        i.payload.validate()?;
        number(i.created_ms)?;
        let key = (i.key.namespace.as_str(), i.key.id.as_str());
        if previous.is_some_and(|p| p >= key) || i.created_ms > p.created_ms {
            return Err(Error::Integrity);
        }
        previous = Some(key);
    }
    Ok(())
}
async fn load(conn: &mut SqliteConnection, scope: &str, id: &str) -> Result<Option<Snapshot>> {
    require_id(id)?;
    let row: Option<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT record_json,created_ms,released_ms FROM cas_snapshot WHERE scope=? AND id=?",
    )
    .bind(scope)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    let Some((raw, created, released)) = row else {
        return Ok(None);
    };
    if raw.len() > MAX_RECORD {
        return Err(Error::Limit);
    }
    let plan: SnapshotPlan = serde_json::from_str(&raw)?;
    validate(scope, &plan)?;
    let released_ms = released.map(unsigned).transpose()?;
    if plan.snapshot_id != id
        || plan.created_ms != unsigned(created)?
        || released_ms.is_some_and(|t| t < plan.created_ms)
    {
        return Err(Error::Integrity);
    }
    let rows:Vec<(String,String,String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT m.namespace,m.ref_id,m.sha256,b.bytes,r.created_ms,r.retired_ms
        FROM cas_snapshot_member m JOIN cas_ref r ON r.scope=m.scope AND r.namespace=m.namespace AND r.id=m.ref_id AND r.sha256=m.sha256
        JOIN cas_blob b ON b.sha256=m.sha256 WHERE m.scope=? AND m.snapshot_id=? ORDER BY m.namespace,m.ref_id LIMIT 257")
        .bind(scope).bind(id).fetch_all(&mut *conn).await.map_err(db)?;
    if rows.len() != plan.items.len() {
        return Err(Error::Integrity);
    }
    for (item, (ns, id, sha, n, created, retired)) in plan.items.iter().zip(rows) {
        if item.key.namespace.as_str() != ns
            || item.key.id != id
            || item.payload
                != (Payload {
                    sha256: sha,
                    bytes: unsigned(n)?,
                })
            || item.created_ms != unsigned(created)?
            || retired
                .map(unsigned)
                .transpose()?
                .is_some_and(|t| released_ms.is_none_or(|r| r > t))
        {
            return Err(Error::Integrity);
        }
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cas_snapshot_member WHERE scope=? AND snapshot_id=?",
    )
    .bind(scope)
    .bind(&plan.snapshot_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    if unsigned(count)? != plan.items.len() as u64 {
        return Err(Error::Integrity);
    }
    Ok(Some(Snapshot { plan, released_ms }))
}
pub(super) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let (a, b): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM cas_snapshot),(SELECT count(*) FROM cas_snapshot_member)",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    if a > MAX_SNAPSHOTS || b > MAX_ROWS {
        return Err(Error::Limit);
    }
    let ids: Vec<(String, String)> =
        sqlx::query_as("SELECT scope,id FROM cas_snapshot ORDER BY scope,id")
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
    for (s, id) in ids {
        let decoded: Scope = serde_json::from_str(&s)?;
        if decoded.key()? != s || load(conn, &s, &id).await?.is_none() {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
impl SharedCas {
    pub async fn preview_snapshot(
        &mut self,
        scope: &Scope,
        label: &str,
        keys: &[RefKey],
        at: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<SnapshotPlan> {
        if keys.is_empty() || keys.len() > MAX_MEMBERS {
            return Err(Error::Limit);
        }
        let mut keys = keys.to_vec();
        keys.sort_by(|a, b| (a.namespace.as_str(), &a.id).cmp(&(b.namespace.as_str(), &b.id)));
        if keys.windows(2).any(|p| p[0] == p[1]) {
            return Err(Error::Exists);
        }
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        for (i, key) in keys.into_iter().enumerate() {
            let r = self.live(scope, &key).await?;
            if at < r.created_ms {
                return Err(Error::Stale);
            }
            self.require_recovery_idle(&r.payload.sha256).await?;
            if !progress(i, 0) {
                return Err(Error::Cancelled);
            }
            if seen.insert(r.payload.sha256.clone()) {
                let path = self.path(&r.payload.sha256)?;
                if existing(&path)?.len() != r.payload.bytes {
                    return Err(Error::Integrity);
                }
                let (n, hash) = copy_hash(File::open(path)?, io::sink(), r.payload.bytes, |n| {
                    progress(i, n)
                })?;
                if n != r.payload.bytes || hash != r.payload.sha256 {
                    return Err(Error::Integrity);
                }
            }
            items.push(SnapshotItem {
                key,
                payload: r.payload,
                created_ms: r.created_ms,
            });
        }
        let s = scope.key()?;
        let mut plan = SnapshotPlan {
            scope_sha256: digest(s.as_bytes()),
            label: label.into(),
            created_ms: at,
            items,
            snapshot_id: String::new(),
        };
        plan.snapshot_id = hash(&plan)?;
        validate(&s, &plan)?;
        Ok(plan)
    }
    pub async fn create_snapshot(
        &mut self,
        scope: &Scope,
        expected: &SnapshotPlan,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Snapshot> {
        if !confirmed {
            return Err(Error::State);
        }
        let s = scope.key()?;
        validate(&s, expected)?;
        if let Some(old) = load(&mut self.conn, &s, &expected.snapshot_id).await? {
            if old.released_ms.is_some() || &old.plan != expected {
                return Err(Error::State);
            }
            // Revalidate bytes even for an idempotent retry.
            let keys: Vec<_> = expected.items.iter().map(|i| i.key.clone()).collect();
            if self
                .preview_snapshot(scope, &expected.label, &keys, expected.created_ms, progress)
                .await?
                != *expected
            {
                return Err(Error::Stale);
            }
            return Ok(old);
        }
        let keys: Vec<_> = expected.items.iter().map(|i| i.key.clone()).collect();
        let fresh = self
            .preview_snapshot(scope, &expected.label, &keys, expected.created_ms, progress)
            .await?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        let (a, b): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM cas_snapshot),(SELECT count(*) FROM cas_snapshot_member)",
        )
        .fetch_one(&mut self.conn)
        .await
        .map_err(db)?;
        if a >= MAX_SNAPSHOTS
            || b.checked_add(number(fresh.items.len() as u64)?)
                .ok_or(Error::Limit)?
                > MAX_ROWS
        {
            return Err(Error::Limit);
        }
        let raw = serde_json::to_string(&fresh)?;
        if raw.len() > MAX_RECORD {
            return Err(Error::Limit);
        }
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_snapshot VALUES(?,?,?,?,NULL)")
            .bind(&s)
            .bind(&fresh.snapshot_id)
            .bind(raw)
            .bind(number(fresh.created_ms)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for i in &fresh.items {
            sqlx::query("INSERT INTO cas_snapshot_member VALUES(?,?,?,?,?)")
                .bind(&s)
                .bind(&fresh.snapshot_id)
                .bind(i.key.namespace.as_str())
                .bind(&i.key.id)
                .bind(&i.payload.sha256)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        let result = load(&mut tx, &s, &fresh.snapshot_id)
            .await?
            .ok_or(Error::Integrity)?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
    pub async fn snapshot(&mut self, scope: &Scope, id: &str) -> Result<Snapshot> {
        load(&mut self.conn, &scope.key()?, id)
            .await?
            .ok_or(Error::Missing)
    }
    pub async fn snapshots(
        &mut self,
        scope: &Scope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<SnapshotPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(a) = after {
            require_id(a)?;
        }
        let s = scope.key()?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM cas_snapshot WHERE scope=? AND id>? ORDER BY id LIMIT ?",
        )
        .bind(&s)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        let mut snapshots = Vec::new();
        for id in ids {
            snapshots.push(
                load(&mut self.conn, &s, &id)
                    .await?
                    .ok_or(Error::Integrity)?,
            );
        }
        let next = if snapshots.len() > limit as usize {
            let _ = snapshots.pop();
            snapshots.last().map(|x| x.plan.snapshot_id.clone())
        } else {
            None
        };
        Ok(SnapshotPage { snapshots, next })
    }
    /// Release protection only; does not delete references or their history.
    pub async fn release_snapshot(
        &mut self,
        scope: &Scope,
        expected: &Snapshot,
        at: u64,
        confirmed: bool,
    ) -> Result<Snapshot> {
        if !confirmed {
            return Err(Error::State);
        }
        let current = self.snapshot(scope, &expected.plan.snapshot_id).await?;
        if &current != expected || current.released_ms.is_some() || at < current.plan.created_ms {
            return Err(Error::Stale);
        }
        let r = sqlx::query(
            "UPDATE cas_snapshot SET released_ms=? WHERE scope=? AND id=? AND released_ms IS NULL",
        )
        .bind(number(at)?)
        .bind(scope.key()?)
        .bind(&current.plan.snapshot_id)
        .execute(&mut self.conn)
        .await
        .map_err(db)?;
        if r.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        self.snapshot(scope, &current.plan.snapshot_id).await
    }
}
