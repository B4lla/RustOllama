//! Dedicated, disposable F16 SQLite lab. No product DB, permissions or execution.
use super::{
    CheckpointStore, CommitMetadata, Job, MAX_CHECKPOINT_BYTES, Operation, StoreFailure, Wire,
    decode,
};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection};

mod archive;
mod notice_delivery;
#[cfg(feature = "scheduler-lab-notice-host")]
pub mod notice_source;
mod notices;
pub use archive::{
    AdmissionLimits, ArchiveBoundary, ArchiveCursor, ArchivePage, ArchiveRecord, ArchiveVerifier,
    JournalUsage,
};
pub use notice_delivery::{
    DeliveryInspection, DeliveryJournal, DeliveryReceipt, DeliveryResolution, DeliveryReview,
    DeliveryStatus, DrainReport, DrainStop, MAX_DELIVERY_BATCHES, MAX_DRAIN_STEPS, NoticeSink,
    ReceiptPage, SinkResult, StepResult,
};
pub use notices::{MAX_NOTICE_GENERATIONS, NoticeBatch, NoticeCount};

const APPLICATION_ID: i64 = 0x52534c42;
const V1: &str = include_str!("../../../../persistence/labs/f16/checkpoint.sql");
const V2: &str = include_str!("../../../../persistence/labs/f16/checkpoint_v2.sql");
const V3: &str = include_str!("../../../../persistence/labs/f16/checkpoint_v3.sql");
const META_SYNC: &str = include_str!("../../../../persistence/labs/f16/checkpoint_meta_sync.sql");
const META_INTEGRITY: &str =
    include_str!("../../../../persistence/labs/f16/checkpoint_meta_integrity.sql");
const GUARD: &str =
    include_str!("../../../../persistence/labs/f16/checkpoint_projection_guard.sql");
const SYNC: &str = include_str!("../../../../persistence/labs/f16/checkpoint_sync.sql");
const INTEGRITY: &str = include_str!("../../../../persistence/labs/f16/checkpoint_integrity.sql");
pub const MAX_HISTORY_PAGE: u32 = 64;
const OBJECTS: &[(&str, &str)] = &[
    ("index", "scheduler_lab_active_job"),
    ("index", "scheduler_lab_active_worker"),
    ("table", "scheduler_lab_attempt"),
    ("table", "scheduler_lab_checkpoint"),
    ("table", "scheduler_lab_generation"),
    ("table", "scheduler_lab_job"),
    ("table", "scheduler_lab_job_event"),
    ("table", "scheduler_lab_occurrence"),
    ("table", "scheduler_lab_occurrence_event"),
    ("table", "scheduler_lab_revision"),
    ("trigger", "scheduler_lab_attempt_no_delete"),
    ("trigger", "scheduler_lab_attempt_no_update"),
    ("trigger", "scheduler_lab_generation_no_delete"),
    ("trigger", "scheduler_lab_generation_no_update"),
    ("trigger", "scheduler_lab_job_event_no_delete"),
    ("trigger", "scheduler_lab_job_event_no_update"),
    ("trigger", "scheduler_lab_job_identity"),
    ("trigger", "scheduler_lab_job_no_delete"),
    ("trigger", "scheduler_lab_occurrence_event_no_delete"),
    ("trigger", "scheduler_lab_occurrence_event_no_update"),
    ("trigger", "scheduler_lab_occurrence_no_delete"),
    ("trigger", "scheduler_lab_occurrence_transition"),
    ("trigger", "scheduler_lab_revision_no_delete"),
    ("trigger", "scheduler_lab_revision_no_update"),
    ("view", "scheduler_lab_expected_job"),
    ("view", "scheduler_lab_expected_occurrence"),
];

const META_OBJECTS: &[(&str, &str)] = &[
    ("table", "scheduler_lab_calendar"),
    ("table", "scheduler_lab_lineage"),
    ("table", "scheduler_lab_control"),
    ("table", "scheduler_lab_grant"),
    ("table", "scheduler_lab_shared"),
    ("table", "scheduler_lab_meta_boundary"),
    ("table", "scheduler_lab_meta_event"),
    ("table", "scheduler_lab_operation_detail"),
    ("view", "scheduler_lab_expected_meta"),
    ("view", "scheduler_lab_actual_meta"),
    ("trigger", "scheduler_lab_calendar_no_delete"),
    ("trigger", "scheduler_lab_calendar_identity"),
    ("trigger", "scheduler_lab_lineage_no_delete"),
    ("trigger", "scheduler_lab_lineage_identity"),
    ("trigger", "scheduler_lab_control_no_delete"),
    ("trigger", "scheduler_lab_control_identity"),
    ("trigger", "scheduler_lab_grant_no_delete"),
    ("trigger", "scheduler_lab_grant_identity"),
    ("trigger", "scheduler_lab_shared_no_delete"),
    ("trigger", "scheduler_lab_shared_identity"),
    ("trigger", "scheduler_lab_meta_boundary_no_update"),
    ("trigger", "scheduler_lab_meta_boundary_no_delete"),
    ("trigger", "scheduler_lab_meta_event_no_update"),
    ("trigger", "scheduler_lab_meta_event_no_delete"),
    ("trigger", "scheduler_lab_operation_detail_no_update"),
    ("trigger", "scheduler_lab_operation_detail_no_delete"),
];

fn unavailable(_: sqlx::Error) -> StoreFailure {
    StoreFailure::Unavailable
}
fn invalid(_: sqlx::Error) -> StoreFailure {
    StoreFailure::Invalid
}
fn signed(n: u64) -> Result<i64, StoreFailure> {
    i64::try_from(n).map_err(|_| StoreFailure::Invalid)
}

fn wire(bytes: &[u8]) -> Result<(Wire, Scope), StoreFailure> {
    if bytes.is_empty() || bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(StoreFailure::Invalid);
    }
    let w: Wire = serde_json::from_slice(bytes).map_err(|_| StoreFailure::Invalid)?;
    let scope = Scope {
        owner: OwnerId::parse(&w.scope.owner).map_err(|_| StoreFailure::Invalid)?,
        workspace: WorkspaceId::parse(&w.scope.workspace).map_err(|_| StoreFailure::Invalid)?,
        project: w
            .scope
            .project
            .as_deref()
            .map(ProjectId::parse)
            .transpose()
            .map_err(|_| StoreFailure::Invalid)?,
        conversation: w
            .scope
            .conversation
            .as_deref()
            .map(ConversationId::parse)
            .transpose()
            .map_err(|_| StoreFailure::Invalid)?,
    };
    decode(&scope, bytes).map_err(|_| StoreFailure::Invalid)?;
    signed(w.generation)?;
    signed(w.observed_ms)?;
    for j in &w.jobs {
        for r in &j.records {
            signed(r.occurrence.due_ms)?;
            signed(r.occurrence.latest_start_ms)?;
        }
    }
    Ok((w, scope))
}

async fn check_schema(conn: &mut SqliteConnection, expected: i64) -> Result<(), StoreFailure> {
    let app: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *conn)
        .await
        .map_err(unavailable)?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(unavailable)?;
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *conn)
        .await
        .map_err(unavailable)?;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type,name LIMIT 100",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(unavailable)?;
    let mut want: Vec<(&str, &str)> = match expected {
        0 => vec![],
        1 => vec![("table", "scheduler_lab_checkpoint")],
        2 => OBJECTS.to_vec(),
        3 => OBJECTS.iter().chain(META_OBJECTS).copied().collect(),
        _ => return Err(StoreFailure::Invalid),
    };
    want.sort_unstable();
    if app != (if expected == 0 { 0 } else { APPLICATION_ID })
        || version != expected
        || fk != 1
        || !objects
            .iter()
            .map(|(t, n)| (t.as_str(), n.as_str()))
            .eq(want.iter().copied())
    {
        return Err(StoreFailure::Invalid);
    }
    Ok(())
}
async fn load_payload(conn: &mut SqliteConnection) -> Result<Option<Vec<u8>>, StoreFailure> {
    let row: Option<Option<Vec<u8>>> = sqlx::query_scalar(
        "SELECT CASE WHEN length(payload) BETWEEN 1 AND ? THEN payload ELSE NULL END FROM scheduler_lab_checkpoint WHERE singleton=1")
        .bind(MAX_CHECKPOINT_BYTES as i64).fetch_optional(&mut *conn).await.map_err(unavailable)?;
    match row {
        None => Ok(None),
        Some(Some(b)) => Ok(Some(b)),
        Some(None) => Err(StoreFailure::Invalid),
    }
}
async fn verify_v2(conn: &mut SqliteConnection, bytes: Option<&[u8]>) -> Result<(), StoreFailure> {
    let bad: i64 = sqlx::query_scalar(INTEGRITY)
        .fetch_one(&mut *conn)
        .await
        .map_err(invalid)?;
    let (count, first, last): (i64, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT count(*),min(generation),max(generation) FROM scheduler_lab_generation",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(invalid)?;
    let fk: Option<(String, Option<i64>, String, i64)> = sqlx::query_as("PRAGMA foreign_key_check")
        .fetch_optional(&mut *conn)
        .await
        .map_err(invalid)?;
    if bad != 0 || fk.is_some() {
        return Err(StoreFailure::Invalid);
    }
    let Some(bytes) = bytes else {
        return if count == 0 {
            Ok(())
        } else {
            Err(StoreFailure::Invalid)
        };
    };
    let (w, _) = wire(bytes)?;
    let generation = signed(w.generation)?;
    let first = first.ok_or(StoreFailure::Invalid)?;
    if last != Some(generation)
        || generation.checked_sub(first).and_then(|n| n.checked_add(1)) != Some(count)
    {
        return Err(StoreFailure::Invalid);
    }
    let (observed, blocked, digest): (i64, i64, Vec<u8>) = sqlx::query_as(
        "SELECT observed_ms,clock_blocked,digest FROM scheduler_lab_generation WHERE generation=?",
    )
    .bind(generation)
    .fetch_one(&mut *conn)
    .await
    .map_err(invalid)?;
    if observed != signed(w.observed_ms)?
        || blocked != (if w.clock_blocked { 1_i64 } else { 0_i64 })
        || digest.as_slice() != &Sha256::digest(bytes)[..]
    {
        return Err(StoreFailure::Invalid);
    }
    Ok(())
}
async fn verify(conn: &mut SqliteConnection, bytes: Option<&[u8]>) -> Result<(), StoreFailure> {
    verify_v2(conn, bytes).await?;
    let bad: i64 = sqlx::query_scalar(META_INTEGRITY)
        .fetch_one(&mut *conn)
        .await
        .map_err(invalid)?;
    if bad != 0 {
        return Err(StoreFailure::Invalid);
    }
    Ok(())
}
async fn install_meta(
    conn: &mut SqliteConnection,
    baseline: Option<i64>,
) -> Result<(), StoreFailure> {
    sqlx::raw_sql(V3)
        .execute(&mut *conn)
        .await
        .map_err(invalid)?;
    sqlx::query("INSERT INTO scheduler_lab_meta_boundary VALUES(1,?)")
        .bind(baseline)
        .execute(&mut *conn)
        .await
        .map_err(invalid)?;
    check_schema(conn, 3).await?;
    sqlx::raw_sql(META_SYNC)
        .execute(&mut *conn)
        .await
        .map_err(invalid)?;
    Ok(())
}
async fn project(
    conn: &mut SqliteConnection,
    bytes: &[u8],
    w: &Wire,
    source: &str,
    operation: &str,
    rejection: Option<&str>,
    detail: Option<&str>,
) -> Result<(), StoreFailure> {
    let digest = Sha256::digest(bytes).to_vec();
    sqlx::query("INSERT INTO scheduler_lab_generation VALUES(?,?,?,?,?,?,?)")
        .bind(signed(w.generation)?)
        .bind(source)
        .bind(operation)
        .bind(rejection)
        .bind(signed(w.observed_ms)?)
        .bind(if w.clock_blocked { 1_i64 } else { 0_i64 })
        .bind(digest)
        .execute(&mut *conn)
        .await
        .map_err(invalid)?;
    let bad: i64 = sqlx::query_scalar(GUARD)
        .fetch_one(&mut *conn)
        .await
        .map_err(invalid)?;
    if bad != 0 {
        return Err(StoreFailure::Invalid);
    }
    sqlx::raw_sql(SYNC)
        .execute(&mut *conn)
        .await
        .map_err(invalid)?;
    if let Some(detail) = detail {
        sqlx::query("INSERT INTO scheduler_lab_operation_detail VALUES(?,?)")
            .bind(signed(w.generation)?)
            .bind(detail)
            .execute(&mut *conn)
            .await
            .map_err(invalid)?;
        sqlx::raw_sql(META_SYNC)
            .execute(&mut *conn)
            .await
            .map_err(invalid)?;
        verify(conn, Some(bytes)).await
    } else {
        verify_v2(conn, Some(bytes)).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GenerationEvent {
    pub generation: u64,
    pub source: String,
    pub operation: String,
    pub rejection: Option<String>,
    pub observed_ms: u64,
    pub clock_blocked: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OccurrenceEvent {
    pub generation: u64,
    pub state: String,
    pub attempt: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AttemptRecord {
    pub attempt: u32,
    pub worker: Option<String>,
    pub first_generation: u64,
    pub baseline: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryPage<T> {
    pub records: Vec<T>,
    pub next: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct JobSummary {
    pub job_id: String,
    pub revision: [u8; 32],
    pub paused: bool,
    pub first_generation: u64,
    pub occurrences: u32,
    pub active: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct JobPage {
    pub records: Vec<JobSummary>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OccurrenceSummary {
    pub due_ms: u64,
    pub latest_start_ms: u64,
    pub state: String,
    pub attempt: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PauseEvent {
    pub generation: u64,
    pub paused: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataKind {
    Calendar,
    Lineage,
    Control,
    Grant,
    Shared,
}
impl MetadataKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Lineage => "lineage",
            Self::Control => "control",
            Self::Grant => "grant",
            Self::Shared => "shared",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataEvent {
    pub generation: u64,
    pub baseline: bool,
    pub detail: Option<String>,
    /// Non-secret checkpoint references; not authorization or measured usage.
    pub record: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedEvent {
    pub generation: u64,
    pub category: String,
    pub detail: Option<String>,
    pub rejection: Option<String>,
}

fn unsigned(v: i64) -> Result<u64, StoreFailure> {
    u64::try_from(v).map_err(|_| StoreFailure::Invalid)
}
fn attempt_no(v: i64) -> Result<u32, StoreFailure> {
    u32::try_from(v)
        .ok()
        .filter(|n| *n <= 16)
        .ok_or(StoreFailure::Invalid)
}
fn page_limit(limit: u32) -> Result<i64, StoreFailure> {
    if !(1..=MAX_HISTORY_PAGE).contains(&limit) {
        return Err(StoreFailure::Invalid);
    }
    Ok(i64::from(limit) + 1)
}
fn finish_page<T>(mut records: Vec<T>, limit: u32, key: impl Fn(&T) -> u64) -> HistoryPage<T> {
    let next = if records.len() > limit as usize {
        let _ = records.pop();
        records.last().map(key)
    } else {
        None
    };
    HistoryPage { records, next }
}
pub struct SqliteCheckpointStore<'a> {
    conn: &'a mut SqliteConnection,
    limits: Option<AdmissionLimits>,
}
impl<'a> SqliteCheckpointStore<'a> {
    pub async fn install(conn: &'a mut SqliteConnection) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 0).await?;
        sqlx::raw_sql(V1)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        sqlx::raw_sql(V2)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        check_schema(&mut tx, 2).await?;
        install_meta(&mut tx, None).await?;
        verify(&mut tx, None).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn, limits: None })
    }

    /// Explicit migration of an existing lab v1. A baseline records only
    /// what was present at migration; earlier attempts/events are unknown.
    /// No implicit migration or product file import.
    pub async fn upgrade(
        conn: &'a mut SqliteConnection,
        scope: &Scope,
    ) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 1).await?;
        let bytes = load_payload(&mut tx).await?;
        let decoded = bytes.as_deref().map(wire).transpose()?;
        if decoded.as_ref().is_some_and(|(_, s)| s != scope) {
            return Err(StoreFailure::Invalid);
        }
        sqlx::raw_sql(V2)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        check_schema(&mut tx, 2).await?;
        match (bytes.as_deref(), decoded) {
            (Some(b), Some((w, _))) => {
                project(&mut tx, b, &w, "baseline", "baseline", None, None).await?
            }
            (None, None) => verify_v2(&mut tx, None).await?,
            _ => return Err(StoreFailure::Invalid),
        }
        let baseline: Option<i64> =
            sqlx::query_scalar("SELECT max(generation) FROM scheduler_lab_generation")
                .fetch_one(&mut *tx)
                .await
                .map_err(invalid)?;
        install_meta(&mut tx, baseline).await?;
        verify(&mut tx, bytes.as_deref()).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn, limits: None })
    }
    /// Explicit v2 -> v3; do not reconstruct metadata history before migration.
    pub async fn upgrade_v2(
        conn: &'a mut SqliteConnection,
        scope: &Scope,
    ) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 2).await?;
        let bytes = load_payload(&mut tx).await?;
        if let Some(b) = bytes.as_deref() {
            let (_, actual) = wire(b)?;
            if &actual != scope {
                return Err(StoreFailure::Invalid);
            }
        }
        verify_v2(&mut tx, bytes.as_deref()).await?;
        let baseline: Option<i64> =
            sqlx::query_scalar("SELECT max(generation) FROM scheduler_lab_generation")
                .fetch_one(&mut *tx)
                .await
                .map_err(invalid)?;
        install_meta(&mut tx, baseline).await?;
        verify(&mut tx, bytes.as_deref()).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn, limits: None })
    }
    pub async fn open(conn: &'a mut SqliteConnection) -> Result<Self, StoreFailure> {
        let mut tx = conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 3).await?;
        let bytes = load_payload(&mut tx).await?;
        verify(&mut tx, bytes.as_deref()).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Self { conn, limits: None })
    }
    async fn write(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
        meta: CommitMetadata,
    ) -> Result<(), StoreFailure> {
        let (next, next_scope) = wire(replacement)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 3).await?;
        let old = load_payload(&mut tx).await?;
        if old.as_deref() != expected {
            return Err(StoreFailure::Conflict);
        }
        verify(&mut tx, old.as_deref()).await?;
        let mut admission_growth = false;
        let source = if let Some(previous) = old.as_deref() {
            let (prev, scope) = wire(previous)?;
            admission_growth = archive::grows_admission(&prev, &next);
            if scope != next_scope
                || prev.parallel != next.parallel
                || next.observed_ms < prev.observed_ms
                || prev.generation.checked_add(1) != Some(next.generation)
            {
                return Err(StoreFailure::Invalid);
            }
            if !(match (&prev.shared, &next.shared) {
                (None, None) => true,
                (None, Some(_)) => prev.jobs.iter().all(|j| {
                    j.records.iter().all(|r| {
                        !r.state.occupies_slot() && (j.control.is_some() || r.attempt == 0)
                    })
                }),
                (Some(a), Some(b)) => a.budget == b.budget,
                _ => false,
            }) {
                return Err(StoreFailure::Invalid);
            }
            // Existing calendar definitions and lineage are immutable. Only a
            // forward horizon cursor is allowed; SQL separately guards records.
            let by_id: std::collections::BTreeMap<&str, &super::JobWire> =
                next.jobs.iter().map(|j| (j.job.id.as_str(), j)).collect();
            for before in &prev.jobs {
                let after = by_id
                    .get(before.job.id.as_str())
                    .ok_or(StoreFailure::Invalid)?;
                if !(match (&before.control, &after.control) {
                    (None, None) => true,
                    (None, Some(_)) => before.records.iter().all(|r| r.attempt == 0),
                    (Some(a), Some(b)) => a.can_evolve(b),
                    _ => false,
                }) {
                    return Err(StoreFailure::Invalid);
                }
                if before.lineage != after.lineage
                    || !(match (&before.plan, &after.plan) {
                        (None, None) => true,
                        (Some(a), Some(b)) => a.can_extend_to(b),
                        _ => false,
                    })
                {
                    return Err(StoreFailure::Invalid);
                }
            }
            let count = sqlx::query(
                "UPDATE scheduler_lab_checkpoint SET payload=? WHERE singleton=1 AND payload=?",
            )
            .bind(replacement)
            .bind(previous)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?
            .rows_affected();
            if count != 1 {
                return Err(StoreFailure::Conflict);
            }
            "transition"
        } else {
            if next.generation != 1 || !next.jobs.is_empty() {
                return Err(StoreFailure::Invalid);
            }
            let count=sqlx::query("INSERT INTO scheduler_lab_checkpoint VALUES(1,?) ON CONFLICT(singleton) DO NOTHING")
                .bind(replacement).execute(&mut *tx).await.map_err(unavailable)?.rows_affected();
            if count != 1 {
                return Err(StoreFailure::Conflict);
            }
            "initial"
        };
        project(
            &mut tx,
            replacement,
            &next,
            source,
            meta.operation.as_str(),
            meta.rejection_code(),
            Some(meta.operation.detail()),
        )
        .await?;
        if admission_growth {
            if let Some(limits) = self.limits {
                let usage = archive::journal_usage(&mut tx).await?;
                if !limits.permits(usage) {
                    return Err(StoreFailure::Quota);
                }
            }
        }
        tx.commit().await.map_err(unavailable)
    }

    /// Metadata event history for a single exact entity. None for legacy
    /// detail means the operation was not recorded before migration.
    pub async fn metadata_history(
        &mut self,
        scope: &Scope,
        kind: MetadataKind,
        job: Option<&str>,
        entity: Option<&str>,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<MetadataEvent>, StoreFailure> {
        let (job, entity) = match (kind, job, entity) {
            (MetadataKind::Shared, None, None) => ("", "scope"),
            (MetadataKind::Grant, Some(j), Some(e)) if super::id_ok(j) && super::id_ok(e) => (j, e),
            (
                MetadataKind::Calendar | MetadataKind::Lineage | MetadataKind::Control,
                Some(j),
                None,
            ) if super::id_ok(j) => (j, ""),
            _ => return Err(StoreFailure::Invalid),
        };
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,i64,Option<String>,String)>=sqlx::query_as(
            "SELECT e.generation,e.baseline,d.detail,e.record FROM scheduler_lab_meta_event e
             LEFT JOIN scheduler_lab_operation_detail d USING(generation)
             WHERE e.kind=? AND e.job_id=? AND e.entity_id=? AND e.generation>? ORDER BY e.generation LIMIT ?")
            .bind(kind.as_str()).bind(job).bind(entity).bind(signed(after)?).bind(limit_sql)
            .fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, b, detail, record)| {
                Ok(MetadataEvent {
                    generation: unsigned(g)?,
                    baseline: b == 1,
                    detail,
                    record,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }
    pub async fn detailed_history(
        &mut self,
        scope: &Scope,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<DetailedEvent>, StoreFailure> {
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,String,Option<String>,Option<String>)>=sqlx::query_as(
            "SELECT g.generation,g.operation,d.detail,g.rejection FROM scheduler_lab_generation g
             LEFT JOIN scheduler_lab_operation_detail d USING(generation) WHERE g.generation>? ORDER BY g.generation LIMIT ?")
            .bind(signed(after)?).bind(limit_sql).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, category, detail, rejection)| {
                Ok(DetailedEvent {
                    generation: unsigned(g)?,
                    category,
                    detail,
                    rejection,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }

    /// UI history includes only state transitions, not raw records, worker
    /// IDs, grant references or prompt/configuration. Pinned to a generation.
    pub async fn ui_occurrence_history(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
        through: u64,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<OccurrenceEvent>, StoreFailure> {
        if !super::id_ok(job)
            || through == 0
            || after > through
            || limit > super::super::presentation::MAX_PAGE
        {
            return Err(StoreFailure::Invalid);
        }
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM scheduler_lab_generation WHERE generation=?)",
        )
        .bind(signed(through)?)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if exists != 1 {
            return Err(StoreFailure::Invalid);
        }
        let rows:Vec<(i64,String,i64)>=sqlx::query_as(
            "SELECT generation,state,attempt FROM scheduler_lab_occurrence_event WHERE job_id=? AND due_ms=? AND generation>? AND generation<=? ORDER BY generation LIMIT ?")
            .bind(job).bind(signed(due)?).bind(signed(after)?).bind(signed(through)?).bind(limit_sql)
            .fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, state, a)| {
                Ok(OccurrenceEvent {
                    generation: unsigned(g)?,
                    state,
                    attempt: attempt_no(a)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }

    /// Exact-scope observation in one read transaction. No authorization.
    /// Pagination is keyset by generation; newly committed events may appear.
    pub async fn history(
        &mut self,
        scope: &Scope,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<GenerationEvent>, StoreFailure> {
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,String,String,Option<String>,i64,i64)>=sqlx::query_as(
            "SELECT generation,source,operation,rejection,observed_ms,clock_blocked FROM scheduler_lab_generation WHERE generation>? ORDER BY generation LIMIT ?")
            .bind(signed(after)?).bind(limit_sql).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, source, operation, rejection, observed, b)| {
                Ok(GenerationEvent {
                    generation: unsigned(g)?,
                    source,
                    operation,
                    rejection,
                    observed_ms: unsigned(observed)?,
                    clock_blocked: b == 1,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }
    pub async fn occurrence_history(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<OccurrenceEvent>, StoreFailure> {
        if !super::id_ok(job) {
            return Err(StoreFailure::Invalid);
        }
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,String,i64)>=sqlx::query_as(
            "SELECT generation,state,attempt FROM scheduler_lab_occurrence_event WHERE job_id=? AND due_ms=? AND generation>? ORDER BY generation LIMIT ?")
            .bind(job).bind(signed(due)?).bind(signed(after)?).bind(limit_sql).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, state, a)| {
                Ok(OccurrenceEvent {
                    generation: unsigned(g)?,
                    state,
                    attempt: attempt_no(a)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }
    /// Current job inventory. The cursor is an opaque local ID, not authority.
    pub async fn jobs(
        &mut self,
        scope: &Scope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<JobPage, StoreFailure> {
        if after.is_some_and(|id| !super::id_ok(id)) {
            return Err(StoreFailure::Invalid);
        }
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows: Vec<(String, String, i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT j.job_id,j.revision,j.paused,j.first_generation,
                (SELECT count(*) FROM scheduler_lab_occurrence o WHERE o.job_id=j.job_id),
                (SELECT count(*) FROM scheduler_lab_occurrence o WHERE o.job_id=j.job_id
                 AND o.state IN ('Claimed','Running','CancelRequested','Unknown'))
             FROM scheduler_lab_job j WHERE (?1 IS NULL OR j.job_id>?1) ORDER BY j.job_id LIMIT ?2",
        )
        .bind(after)
        .bind(limit_sql)
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?;
        let mut records = rows
            .into_iter()
            .map(|(job_id, revision, paused, first, count, active)| {
                let revision = serde_json::from_str::<[u8; 32]>(&revision)
                    .map_err(|_| StoreFailure::Invalid)?;
                let occurrences = u32::try_from(count).map_err(|_| StoreFailure::Invalid)?;
                let active = u32::try_from(active).map_err(|_| StoreFailure::Invalid)?;
                if !(1..=128).contains(&occurrences) || active > 1 {
                    return Err(StoreFailure::Invalid);
                }
                Ok(JobSummary {
                    job_id,
                    revision,
                    paused: paused == 1,
                    first_generation: unsigned(first)?,
                    occurrences,
                    active,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            records.last().map(|r| r.job_id.clone())
        } else {
            None
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(JobPage { records, next })
    }

    /// The immutable configuration of this exact revision, if present.
    /// Contains references/digests and model/account labels, never prompt contents.
    pub async fn revision(
        &mut self,
        scope: &Scope,
        job: &str,
        revision: [u8; 32],
    ) -> Result<Option<Job>, StoreFailure> {
        if !super::id_ok(job) {
            return Err(StoreFailure::Invalid);
        }
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rev = serde_json::to_string(&revision).map_err(|_| StoreFailure::Invalid)?;
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT configuration FROM scheduler_lab_revision WHERE job_id=? AND revision=?",
        )
        .bind(job)
        .bind(rev)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?;
        let result = raw
            .map(|v| serde_json::from_str::<Job>(&v).map_err(|_| StoreFailure::Invalid))
            .transpose()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }

    /// Current occurrence projection, with None including due=0.
    pub async fn occurrences(
        &mut self,
        scope: &Scope,
        job: &str,
        after: Option<u64>,
        limit: u32,
    ) -> Result<HistoryPage<OccurrenceSummary>, StoreFailure> {
        if !super::id_ok(job) {
            return Err(StoreFailure::Invalid);
        }
        let limit_sql = page_limit(limit)?;
        let after = after.map(signed).transpose()?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows: Vec<(i64, i64, String, i64)> = sqlx::query_as(
            "SELECT due_ms,latest_start_ms,state,attempt FROM scheduler_lab_occurrence
             WHERE job_id=?1 AND (?2 IS NULL OR due_ms>?2) ORDER BY due_ms LIMIT ?3",
        )
        .bind(job)
        .bind(after)
        .bind(limit_sql)
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(due, latest, state, a)| {
                Ok(OccurrenceSummary {
                    due_ms: unsigned(due)?,
                    latest_start_ms: unsigned(latest)?,
                    state,
                    attempt: attempt_no(a)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.due_ms))
    }
    pub async fn pause_history(
        &mut self,
        scope: &Scope,
        job: &str,
        after: u64,
        limit: u32,
    ) -> Result<HistoryPage<PauseEvent>, StoreFailure> {
        if !super::id_ok(job) {
            return Err(StoreFailure::Invalid);
        }
        let limit_sql = page_limit(limit)?;
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,i64)>=sqlx::query_as(
            "SELECT generation,paused FROM scheduler_lab_job_event WHERE job_id=? AND generation>? ORDER BY generation LIMIT ?")
            .bind(job).bind(signed(after)?).bind(limit_sql).fetch_all(&mut *tx).await.map_err(unavailable)?;
        let records = rows
            .into_iter()
            .map(|(g, b)| {
                Ok(PauseEvent {
                    generation: unsigned(g)?,
                    paused: b == 1,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(finish_page(records, limit, |r| r.generation))
    }

    /// Verified timeline metadata from the checkpoint (not normalized SQL).
    pub async fn timeline(
        &mut self,
        scope: &Scope,
        job: &str,
    ) -> Result<super::TimelineInfo, StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 3).await?;
        let bytes = load_payload(&mut tx).await?.ok_or(StoreFailure::Invalid)?;
        verify(&mut tx, Some(&bytes)).await?;
        let (state, _) = decode(scope, &bytes).map_err(|_| StoreFailure::Invalid)?;
        let info = state
            .timeline(scope, job)
            .map_err(|_| StoreFailure::Invalid)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(info)
    }

    pub async fn attempts(
        &mut self,
        scope: &Scope,
        job: &str,
        due: u64,
    ) -> Result<Vec<AttemptRecord>, StoreFailure> {
        if !super::id_ok(job) {
            return Err(StoreFailure::Invalid);
        }
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        verify_scope(&mut tx, scope).await?;
        let rows:Vec<(i64,Option<String>,i64,i64)>=sqlx::query_as(
            "SELECT attempt,worker,first_generation,baseline FROM scheduler_lab_attempt WHERE job_id=? AND due_ms=? ORDER BY attempt LIMIT 17")
            .bind(job).bind(signed(due)?).fetch_all(&mut *tx).await.map_err(unavailable)?;
        if rows.len() > 16 {
            return Err(StoreFailure::Invalid);
        }
        let records = rows
            .into_iter()
            .map(|(a, worker, g, b)| {
                Ok(AttemptRecord {
                    attempt: attempt_no(a)?,
                    worker,
                    first_generation: unsigned(g)?,
                    baseline: b == 1,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        tx.commit().await.map_err(unavailable)?;
        Ok(records)
    }
}
async fn verify_scope(conn: &mut SqliteConnection, scope: &Scope) -> Result<(), StoreFailure> {
    check_schema(conn, 3).await?;
    let bytes = load_payload(conn).await?.ok_or(StoreFailure::Invalid)?;
    verify(conn, Some(&bytes)).await?;
    let (_, actual) = wire(&bytes)?;
    if &actual != scope {
        return Err(StoreFailure::Invalid);
    }
    Ok(())
}
impl CheckpointStore for SqliteCheckpointStore<'_> {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        let mut tx = self.conn.begin().await.map_err(unavailable)?;
        check_schema(&mut tx, 3).await?;
        let bytes = load_payload(&mut tx).await?;
        verify(&mut tx, bytes.as_deref()).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(bytes)
    }
    async fn compare_and_swap(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), StoreFailure> {
        self.write(
            expected,
            replacement,
            CommitMetadata {
                operation: Operation::Unspecified,
                rejection: None,
            },
        )
        .await
    }
    async fn commit(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
        meta: CommitMetadata,
    ) -> Result<(), StoreFailure> {
        self.write(expected, replacement, meta).await
    }
}
