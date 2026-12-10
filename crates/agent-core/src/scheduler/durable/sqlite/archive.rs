//! Scope-checked, read-only logical archive. No physical backup, encryption,
//! authenticity or pruning. Admission thresholds never block release/cancel.
use super::{
    SqliteCheckpointStore, StoreFailure, Wire, invalid, page_limit, signed, unavailable, unsigned,
    verify_scope,
};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection};

const ROWS: &str = include_str!("../../../../../persistence/labs/f16/checkpoint_archive_rows.sql");
const MAX_RECORD_BYTES: i64 = 1024 * 1024;
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionLimits {
    pub max_history_rows: u64,
    pub max_history_payload_bytes: u64,
}
impl AdmissionLimits {
    pub(super) fn permits(self, usage: JournalUsage) -> bool {
        usage.history_rows <= self.max_history_rows
            && usage.history_payload_bytes <= self.max_history_payload_bytes
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalUsage {
    pub history_rows: u64,
    pub history_payload_bytes: u64,
    pub checkpoint_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveBoundary {
    pub first_generation: u64,
    pub through_generation: u64,
    pub checkpoint_sha256: [u8; 32],
    pub scope_sha256: [u8; 32],
    pub metadata_baseline: Option<u64>,
    pub history_rows: u64,
    pub history_payload_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveCursor {
    pub generation: u64,
    pub kind: u8,
    pub job: String,
    pub due_ms: i64,
    pub entity: String,
    pub attempt: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveRecord {
    pub key: ArchiveCursor,
    pub record: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivePage {
    pub boundary: ArchiveBoundary,
    pub after: Option<ArchiveCursor>,
    pub records: Vec<ArchiveRecord>,
    pub next: Option<ArchiveCursor>,
    pub page_sha256: [u8; 32],
}
impl ArchivePage {
    fn digest(&self) -> Result<[u8; 32], StoreFailure> {
        let bytes = serde_json::to_vec(&(
            "rust-ai-f16-archive-v1",
            &self.boundary,
            &self.after,
            &self.records,
            &self.next,
        ))
        .map_err(|_| StoreFailure::Invalid)?;
        Ok(Sha256::digest(bytes).into())
    }
    /// Corruption detection only; not a signature, complete export or receipt.
    pub fn verify_digest(&self) -> Result<bool, StoreFailure> {
        Ok(self.digest()? == self.page_sha256)
    }
}

/// Verify a complete sequence against a boundary obtained from a trusted
/// reader. This detects accidental missing/duplicate pages, wrong order and
/// totals, not a forged archive or authenticated delivery. No buffering of
/// previous pages, no file writes, no authority to prune.
pub struct ArchiveVerifier {
    boundary: ArchiveBoundary,
    after: Option<ArchiveCursor>,
    rows: u64,
    bytes: u64,
    last_generation: Option<u64>,
    complete: bool,
}
impl ArchiveVerifier {
    pub fn new(boundary: ArchiveBoundary) -> Result<Self, StoreFailure> {
        if boundary.first_generation == 0
            || boundary.first_generation > boundary.through_generation
            || boundary.through_generation > i64::MAX as u64
            || boundary.history_rows == 0
        {
            return Err(StoreFailure::Invalid);
        }
        Ok(Self {
            boundary,
            after: None,
            rows: 0,
            bytes: 0,
            last_generation: None,
            complete: false,
        })
    }
    pub fn complete(&self) -> bool {
        self.complete
    }
    pub fn accept(&mut self, page: &ArchivePage) -> Result<(), StoreFailure> {
        if self.complete
            || page.boundary != self.boundary
            || page.after != self.after
            || page.records.is_empty()
            || page.records.len() > 4
        {
            return Err(StoreFailure::Invalid);
        }
        let mut last = self.after.clone();
        let mut rows = self.rows;
        let mut bytes = self.bytes;
        let mut generation = self.last_generation;
        let mut size = 0usize;
        for item in &page.records {
            let k = &item.key;
            if k.generation < self.boundary.first_generation
                || k.generation > self.boundary.through_generation
                || k.kind > 5
                || k.job.len() > 128
                || k.entity.len() > 256
                || k.attempt > 16
                || k.due_ms < -1
                || item.record.len() > MAX_RECORD_BYTES as usize
                || last.as_ref().is_some_and(|x| x >= k)
            {
                return Err(StoreFailure::Invalid);
            }
            if k.kind == 0 {
                let expected =
                    generation.map_or(Some(self.boundary.first_generation), |g| g.checked_add(1));
                if expected != Some(k.generation)
                    || !k.job.is_empty()
                    || k.due_ms != -1
                    || !k.entity.is_empty()
                    || k.attempt != 0
                {
                    return Err(StoreFailure::Invalid);
                }
                generation = Some(k.generation);
            } else if generation != Some(k.generation) {
                return Err(StoreFailure::Invalid);
            }
            rows = rows.checked_add(1).ok_or(StoreFailure::Quota)?;
            bytes = bytes
                .checked_add(item.record.len() as u64)
                .ok_or(StoreFailure::Quota)?;
            size = size
                .checked_add(
                    serde_json::to_vec(item)
                        .map_err(|_| StoreFailure::Invalid)?
                        .len(),
                )
                .ok_or(StoreFailure::Quota)?;
            if size > MAX_PAGE_BYTES
                || rows > self.boundary.history_rows
                || bytes > self.boundary.history_payload_bytes
            {
                return Err(StoreFailure::Invalid);
            }
            last = Some(k.clone());
        }
        if !page.verify_digest()? {
            return Err(StoreFailure::Invalid);
        }
        if let Some(next) = &page.next {
            if Some(next) != last.as_ref() || rows == self.boundary.history_rows {
                return Err(StoreFailure::Invalid);
            }
        } else if rows != self.boundary.history_rows
            || bytes != self.boundary.history_payload_bytes
            || generation != Some(self.boundary.through_generation)
        {
            return Err(StoreFailure::Invalid);
        }
        self.after = last;
        self.rows = rows;
        self.bytes = bytes;
        self.last_generation = generation;
        self.complete = page.next.is_none();
        Ok(())
    }
}

pub(super) fn grows_admission(prev: &Wire, next: &Wire) -> bool {
    if next.jobs.len() > prev.jobs.len() || (prev.shared.is_none() && next.shared.is_some()) {
        return true;
    }
    next.jobs.iter().any(|n| {
        let Some(p) = prev.jobs.iter().find(|p| p.job.id == n.job.id) else {
            return true;
        };
        if p.plan != n.plan
            || n.records.len() > p.records.len()
            || n.records.iter().any(|r| {
                p.records
                    .iter()
                    .find(|b| b.occurrence.due_ms == r.occurrence.due_ms)
                    .is_none_or(|b| r.attempt > b.attempt)
            })
        {
            return true;
        }
        match (&p.control, &n.control) {
            (None, Some(_)) => true,
            (Some(p), Some(n)) => n.grant_count() > p.grant_count(),
            _ => false,
        }
    })
}
pub(super) async fn journal_usage(
    conn: &mut SqliteConnection,
) -> Result<JournalUsage, StoreFailure> {
    let sql = format!(
        "WITH archive AS ({ROWS}) SELECT count(*),coalesce(sum(length(CAST(record AS BLOB))),0) FROM archive"
    );
    let (rows, bytes): (i64, i64) = sqlx::query_as(&sql)
        .fetch_one(&mut *conn)
        .await
        .map_err(invalid)?;
    let checkpoint: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(length(payload)),0) FROM scheduler_lab_checkpoint")
            .fetch_one(&mut *conn)
            .await
            .map_err(invalid)?;
    Ok(JournalUsage {
        history_rows: unsigned(rows)?,
        history_payload_bytes: unsigned(bytes)?,
        checkpoint_bytes: unsigned(checkpoint)?,
    })
}
fn scope_digest(scope: &Scope) -> Result<[u8; 32], StoreFailure> {
    let bytes = serde_json::to_vec(&super::super::ScopeWire::from(scope))
        .map_err(|_| StoreFailure::Invalid)?;
    Ok(Sha256::digest(bytes).into())
}
async fn boundary_at(
    conn: &mut SqliteConnection,
    scope: &Scope,
    through: Option<u64>,
) -> Result<ArchiveBoundary, StoreFailure> {
    let (first, last): (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT min(generation),max(generation) FROM scheduler_lab_generation")
            .fetch_one(&mut *conn)
            .await
            .map_err(invalid)?;
    let first = first.ok_or(StoreFailure::Invalid)?;
    let last = last.ok_or(StoreFailure::Invalid)?;
    let end = through.map(signed).transpose()?.unwrap_or(last);
    if end < first || end > last {
        return Err(StoreFailure::Invalid);
    }
    let hash: Vec<u8> =
        sqlx::query_scalar("SELECT digest FROM scheduler_lab_generation WHERE generation=?")
            .bind(end)
            .fetch_one(&mut *conn)
            .await
            .map_err(invalid)?;
    let baseline: Option<i64> = sqlx::query_scalar(
        "SELECT baseline_generation FROM scheduler_lab_meta_boundary WHERE singleton=1",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(invalid)?;
    let sql = format!(
        "WITH archive AS ({ROWS}) SELECT count(*),coalesce(sum(length(CAST(record AS BLOB))),0) FROM archive WHERE generation BETWEEN ? AND ?"
    );
    let (rows, bytes): (i64, i64) = sqlx::query_as(&sql)
        .bind(first)
        .bind(end)
        .fetch_one(&mut *conn)
        .await
        .map_err(invalid)?;
    Ok(ArchiveBoundary {
        first_generation: unsigned(first)?,
        through_generation: unsigned(end)?,
        history_rows: unsigned(rows)?,
        history_payload_bytes: unsigned(bytes)?,
        checkpoint_sha256: hash.try_into().map_err(|_| StoreFailure::Invalid)?,
        scope_sha256: scope_digest(scope)?,
        metadata_baseline: baseline.map(unsigned).transpose()?,
    })
}
impl SqliteCheckpointStore<'_> {
    /// Adapter-local policy supplied by trusted host. Not persistent, not an
    /// on-disk byte cap. Reopen must explicitly reapply it. Critical writes
    /// and existing leases can exceed it; new admission rolls back atomically.
    pub fn set_admission_limits(&mut self, limits: AdmissionLimits) -> Result<(), StoreFailure> {
        if limits.max_history_rows == 0 || limits.max_history_payload_bytes == 0 {
            return Err(StoreFailure::Invalid);
        }
        self.limits = Some(limits);
        Ok(())
    }
    pub async fn journal_usage(&mut self, scope: &Scope) -> Result<JournalUsage, StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let usage = journal_usage(&mut tx).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(usage)
    }
    pub async fn archive_boundary(
        &mut self,
        scope: &Scope,
    ) -> Result<ArchiveBoundary, StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let b = boundary_at(&mut tx, scope, None).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(b)
    }
    /// Export a pinned inclusive generation prefix. New commits do not move
    /// the boundary. Keyset paging; byte and row limits; no file output.
    pub async fn archive_page(
        &mut self,
        scope: &Scope,
        boundary: &ArchiveBoundary,
        after: Option<&ArchiveCursor>,
        limit: u32,
    ) -> Result<ArchivePage, StoreFailure> {
        let count = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        if &boundary_at(&mut tx, scope, Some(boundary.through_generation)).await? != boundary {
            return Err(StoreFailure::Invalid);
        }
        let first = signed(boundary.first_generation)?;
        let last = signed(boundary.through_generation)?;
        let (g, k, j, d, e, a) = if let Some(c) = after {
            if c.generation < boundary.first_generation
                || c.generation > boundary.through_generation
                || c.kind > 5
                || c.job.len() > 128
                || c.entity.len() > 256
                || c.attempt > 16
                || c.due_ms < -1
            {
                return Err(StoreFailure::Invalid);
            }
            let g = signed(c.generation)?;
            let check = format!(
                "WITH archive AS ({ROWS}) SELECT EXISTS(SELECT 1 FROM archive WHERE (generation,kind,job_id,due_ms,entity_id,attempt)=(?,?,?,?,?,?))"
            );
            let found: i64 = sqlx::query_scalar(&check)
                .bind(g)
                .bind(i64::from(c.kind))
                .bind(&c.job)
                .bind(c.due_ms)
                .bind(&c.entity)
                .bind(i64::from(c.attempt))
                .fetch_one(&mut *tx)
                .await
                .map_err(invalid)?;
            if found != 1 {
                return Err(StoreFailure::Invalid);
            }
            (
                g,
                i64::from(c.kind),
                c.job.as_str(),
                c.due_ms,
                c.entity.as_str(),
                i64::from(c.attempt),
            )
        } else {
            (0, 0, "", -1, "", 0)
        };
        let sql=format!("WITH archive AS ({ROWS}) SELECT generation,kind,job_id,due_ms,entity_id,attempt,
            CASE WHEN length(CAST(record AS BLOB))<=? THEN record ELSE NULL END
            FROM archive WHERE generation BETWEEN ? AND ? AND (generation,kind,job_id,due_ms,entity_id,attempt)>(?,?,?,?,?,?)
            ORDER BY generation,kind,job_id,due_ms,entity_id,attempt LIMIT ?");
        // Bound memory independently of the caller's page count: at most
        // five 1 MiB rows are fetched, including a lookahead.
        let rows: Vec<(i64, i64, String, i64, String, i64, Option<String>)> = sqlx::query_as(&sql)
            .bind(MAX_RECORD_BYTES)
            .bind(first)
            .bind(last)
            .bind(g)
            .bind(k)
            .bind(j)
            .bind(d)
            .bind(e)
            .bind(a)
            .bind(count.min(5))
            .fetch_all(&mut *tx)
            .await
            .map_err(invalid)?;
        let fetched = rows.len();
        let mut records = Vec::new();
        let mut size = 0usize;
        for (g, k, j, d, e, a, record) in rows {
            if records.len() >= (limit as usize).min(4) {
                break;
            }
            let record = record.ok_or(StoreFailure::Quota)?;
            let key = ArchiveCursor {
                generation: unsigned(g)?,
                kind: u8::try_from(k).map_err(|_| StoreFailure::Invalid)?,
                job: j,
                due_ms: d,
                entity: e,
                attempt: u32::try_from(a).map_err(|_| StoreFailure::Invalid)?,
            };
            // Count the escaped JSON record, not just its unescaped payload.
            let item = ArchiveRecord { key, record };
            let n = serde_json::to_vec(&item)
                .map_err(|_| StoreFailure::Invalid)?
                .len();
            let next = size.checked_add(n).ok_or(StoreFailure::Quota)?;
            if next > MAX_PAGE_BYTES {
                if records.is_empty() {
                    return Err(StoreFailure::Quota);
                }
                break;
            }
            size = next;
            records.push(item);
        }
        let next = if records.len() < fetched {
            records.last().map(|r| r.key.clone())
        } else {
            None
        };
        let mut page = ArchivePage {
            boundary: boundary.clone(),
            after: after.cloned(),
            records,
            next,
            page_sha256: [0; 32],
        };
        page.page_sha256 = page.digest()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(page)
    }
}
