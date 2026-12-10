//! Opt-in, separate SQLite consumer journal. No OS calls, product daemon,
//! authenticated source identity, or exactly-once delivery claim.
use super::{invalid, signed, unavailable, unsigned, NoticeBatch, SqliteCheckpointStore, StoreFailure};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection};

const SCHEMA: &str = include_str!("../../../../../persistence/labs/f16/notice_delivery.sql");
const APP: i64 = 1381191244;
const MAX_BATCH_BYTES: usize = 65536;
pub const MAX_DELIVERY_BATCHES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus { Pending, Accepted, NoEffect, ReviewedAccepted, ReviewedDiscarded, Empty }
impl DeliveryStatus {
    fn decode(value: i64) -> Result<Self, StoreFailure> {
        match value {
            0 => Ok(Self::Pending), 1 => Ok(Self::Accepted), 2 => Ok(Self::NoEffect),
            3 => Ok(Self::ReviewedAccepted), 4 => Ok(Self::ReviewedDiscarded),
            5 => Ok(Self::Empty), _ => Err(StoreFailure::Invalid),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkResult {
    /// Host accepted the batch for submission; not proof a person saw it.
    Accepted,
    /// Host establishes that no effect occurred. The batch is not replayed.
    NoEffect,
    /// No reliable answer. Leave the durable intent pending.
    Unknown,
}
#[allow(async_fn_in_trait)]
pub trait NoticeSink {
    async fn submit(&mut self, batch: &NoticeBatch) -> SinkResult;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryResolution { ConfirmAccepted, DiscardUncertain }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReview {
    pub start_generation: u64,
    pub batch: NoticeBatch,
    pub review_digest: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepResult {
    Idle { cursor: u64 },
    Advanced { cursor: u64, status: DeliveryStatus },
    NeedsReview(DeliveryReview),
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    start: u64, end: u64, anchor: [u8; 32], bytes: Vec<u8>, status: DeliveryStatus,
}
impl Row {
    fn batch(&self) -> Result<NoticeBatch, StoreFailure> {
        if self.bytes.is_empty() || self.bytes.len() > MAX_BATCH_BYTES { return Err(StoreFailure::Invalid); }
        let b: NoticeBatch = serde_json::from_slice(&self.bytes).map_err(|_| StoreFailure::Invalid)?;
        if b.scanned_through != self.end || b.through_generation < self.end
            || self.end <= self.start || self.end - self.start > super::MAX_NOTICE_GENERATIONS
            || (b.records.is_empty() != (self.status == DeliveryStatus::Empty)) {
            return Err(StoreFailure::Invalid);
        }
        Ok(b)
    }
    fn review(&self) -> Result<DeliveryReview, StoreFailure> {
        let mut hash = Sha256::new();
        hash.update(b"rustollama-f16-notice-review-v1");
        hash.update(self.start.to_be_bytes());
        hash.update(self.end.to_be_bytes());
        hash.update(self.anchor);
        hash.update(&self.bytes);
        Ok(DeliveryReview { start_generation: self.start, batch: self.batch()?, review_digest: hash.finalize().into() })
    }
}
type RawRow = (i64, i64, Vec<u8>, Vec<u8>, i64);

async fn schema(conn: &mut SqliteConnection, installed: bool) -> Result<(), StoreFailure> {
    let app: i64 = sqlx::query_scalar("PRAGMA application_id").fetch_one(&mut *conn).await.map_err(unavailable)?;
    let v: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *conn).await.map_err(unavailable)?;
    let objects: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name LIMIT 16")
        .fetch_all(&mut *conn).await.map_err(unavailable)?;
    let expected = ["notice_delivery", "notice_delivery_append", "notice_delivery_no_delete",
        "notice_delivery_transition", "notice_origin", "notice_origin_no_delete", "notice_origin_no_update"];
    if installed {
        if app != APP || v != 1 || !objects.iter().map(String::as_str).eq(expected) { return Err(StoreFailure::Invalid); }
    } else if app != 0 || v != 0 || !objects.is_empty() { return Err(StoreFailure::Invalid); }
    Ok(())
}
async fn origin(conn: &mut SqliteConnection) -> Result<(u64, [u8; 32]), StoreFailure> {
    let (g, hash): (i64, Vec<u8>) = sqlx::query_as("SELECT generation,digest FROM notice_origin WHERE singleton=1")
        .fetch_one(&mut *conn).await.map_err(invalid)?;
    Ok((unsigned(g)?, hash.try_into().map_err(|_| StoreFailure::Invalid)?))
}
async fn latest(conn: &mut SqliteConnection) -> Result<Option<Row>, StoreFailure> {
    let raw: Option<RawRow> = sqlx::query_as("SELECT start_generation,end_generation,end_digest,batch,status FROM notice_delivery ORDER BY start_generation DESC LIMIT 1")
        .fetch_optional(&mut *conn).await.map_err(unavailable)?;
    raw.map(|(start,end,hash,bytes,status)| Ok(Row { start: unsigned(start)?, end: unsigned(end)?,
        anchor: hash.try_into().map_err(|_| StoreFailure::Invalid)?, bytes, status: DeliveryStatus::decode(status)? })).transpose()
}
async fn journal_check(conn: &mut SqliteConnection) -> Result<(), StoreFailure> {
    schema(conn, true).await?;
    let (g, _) = origin(conn).await?;
    let (count, broken): (i64, i64) = sqlx::query_as(
        "WITH chain AS (SELECT start_generation,status,
            lag(end_generation,1,?1) OVER (ORDER BY start_generation) AS previous,
            lead(start_generation) OVER (ORDER BY start_generation) AS next
            FROM notice_delivery)
         SELECT count(*),coalesce(sum(CASE WHEN start_generation<>previous OR (status=0 AND next IS NOT NULL) THEN 1 ELSE 0 END),0) FROM chain")
        .bind(signed(g)?).fetch_one(&mut *conn).await.map_err(invalid)?;
    if unsigned(count)? > MAX_DELIVERY_BATCHES || broken != 0 { return Err(StoreFailure::Invalid); }
    Ok(())
}

pub struct DeliveryJournal<'a> { conn: &'a mut SqliteConnection }
impl<'a> DeliveryJournal<'a> {
    /// Explicit install starts at the current committed generation; never
    /// sends historical notices on first use. Requires a separate empty DB.
    pub async fn install(conn: &'a mut SqliteConnection, source: &mut SqliteCheckpointStore<'_>, scope: &Scope)
        -> Result<Self, StoreFailure> {
        let (g, hash) = source.notice_anchor(scope, None).await?;
        let mut tx = conn.begin().await.map_err(unavailable)?;
        schema(&mut tx, false).await?;
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await.map_err(unavailable)?;
        sqlx::query("INSERT INTO notice_origin VALUES(1,?,?)").bind(signed(g)?).bind(hash.to_vec())
            .execute(&mut *tx).await.map_err(unavailable)?;
        journal_check(&mut tx).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn })
    }
    pub async fn open(conn: &'a mut SqliteConnection) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(unavailable)?;
        journal_check(&mut tx).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn })
    }
    async fn observed(&mut self, source: &mut SqliteCheckpointStore<'_>, scope: &Scope)
        -> Result<(u64, Option<Row>), StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        journal_check(&mut tx).await?;
        let (start, digest) = origin(&mut tx).await?;
        let row = latest(&mut tx).await?;
        tx.commit().await.map_err(unavailable)?;
        if source.notice_anchor(scope, Some(start)).await? != (start, digest) { return Err(StoreFailure::Invalid); }
        if let Some(r) = &row {
            if source.notice_anchor(scope, Some(r.end)).await? != (r.end, r.anchor) { return Err(StoreFailure::Invalid); }
            let batch = r.batch()?;
            if source.notice_batch(scope, r.start, batch.through_generation).await? != batch { return Err(StoreFailure::Invalid); }
        }
        Ok((start, row))
    }
    async fn append(&mut self, expected: Option<&Row>, row: &Row, status: i64) -> Result<(), StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        journal_check(&mut tx).await?;
        if latest(&mut tx).await?.as_ref() != expected { return Err(StoreFailure::Conflict); }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notice_delivery").fetch_one(&mut *tx).await.map_err(unavailable)?;
        if unsigned(count)? >= MAX_DELIVERY_BATCHES { return Err(StoreFailure::Quota); }
        sqlx::query("INSERT INTO notice_delivery VALUES(?,?,?,?,?)")
            .bind(signed(row.start)?).bind(signed(row.end)?).bind(row.anchor.to_vec()).bind(&row.bytes).bind(status)
            .execute(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(())
    }
    async fn finish(&mut self, expected: &Row, status: i64) -> Result<(), StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        journal_check(&mut tx).await?;
        if expected.status != DeliveryStatus::Pending || latest(&mut tx).await?.as_ref() != Some(expected) {
            return Err(StoreFailure::Conflict);
        }
        let n = sqlx::query("UPDATE notice_delivery SET status=? WHERE start_generation=? AND status=0")
            .bind(status).bind(signed(expected.start)?).execute(&mut *tx).await.map_err(unavailable)?.rows_affected();
        if n != 1 { return Err(StoreFailure::Conflict); }
        tx.commit().await.map_err(unavailable)?;
        Ok(())
    }
    /// One bounded step. A competing consumer cannot submit a batch whose
    /// intent it did not durably append. Cancelled futures and uncertain
    /// commits must reopen and inspect; pending intents are never replayed.
    pub async fn step<S: NoticeSink>(&mut self, source: &mut SqliteCheckpointStore<'_>, scope: &Scope, sink: &mut S)
        -> Result<StepResult, StoreFailure> {
        let (origin, previous) = self.observed(source, scope).await?;
        if let Some(r) = &previous {
            if r.status == DeliveryStatus::Pending { return Ok(StepResult::NeedsReview(r.review()?)); }
        }
        let cursor = previous.as_ref().map_or(origin, |r| r.end);
        let (through, _) = source.notice_anchor(scope, None).await?;
        if through == cursor { return Ok(StepResult::Idle { cursor }); }
        let batch = source.notice_batch(scope, cursor, through).await?;
        let (end, anchor) = source.notice_anchor(scope, Some(batch.scanned_through)).await?;
        let bytes = serde_json::to_vec(&batch).map_err(|_| StoreFailure::Invalid)?;
        let empty = batch.records.is_empty();
        let row = Row { start: cursor, end, anchor, bytes, status: if empty { DeliveryStatus::Empty } else { DeliveryStatus::Pending } };
        row.batch()?;
        self.append(previous.as_ref(), &row, if empty { 5 } else { 0 }).await?;
        if empty { return Ok(StepResult::Advanced { cursor: end, status: DeliveryStatus::Empty }); }
        let status = match sink.submit(&batch).await {
            SinkResult::Unknown => return Ok(StepResult::NeedsReview(row.review()?)),
            SinkResult::Accepted => (1, DeliveryStatus::Accepted),
            SinkResult::NoEffect => (2, DeliveryStatus::NoEffect),
        };
        self.finish(&row, status.0).await?;
        Ok(StepResult::Advanced { cursor: end, status: status.1 })
    }
    /// Only call after independently excluding the old consumer/OS submit
    /// operation. Confirmation is not proof of OS delivery or an auth grant.
    /// No replay even when an operator discards an uncertain batch.
    pub async fn resolve(&mut self, source: &mut SqliteCheckpointStore<'_>, scope: &Scope,
        review: &DeliveryReview, resolution: DeliveryResolution, exclusive_review_confirmed: bool)
        -> Result<DeliveryStatus, StoreFailure> {
        if !exclusive_review_confirmed { return Err(StoreFailure::Invalid); }
        let (_, row) = self.observed(source, scope).await?;
        let row = row.ok_or(StoreFailure::Conflict)?;
        if row.status != DeliveryStatus::Pending || &row.review()? != review { return Err(StoreFailure::Conflict); }
        let (code, status) = match resolution {
            DeliveryResolution::ConfirmAccepted => (3, DeliveryStatus::ReviewedAccepted),
            DeliveryResolution::DiscardUncertain => (4, DeliveryStatus::ReviewedDiscarded),
        };
        self.finish(&row, code).await?;
        Ok(status)
    }
}
