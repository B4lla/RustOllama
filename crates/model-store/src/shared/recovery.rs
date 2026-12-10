//! Explicit local operator recovery. Trusted quiescent root, cooperative lock.
//! No secure erase, real runtime proof, automatic purge or auth. Registered
//! retired blobs use a separate explicit removal path; metadata remains immutable.
use super::{
    Error, Limits, MAX_PAGE, MAX_ROWS, Payload, RefKey, Result, Scope, SharedCas, db, digest,
    disk_blobs, id, number, staging_bytes, sum, unsigned,
};
use crate::{copy_hash, ensure_dir, publish, regular, verify_file};
use serde::Serialize;
use sqlx::{Connection, SqliteConnection};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OperationKind {
    Repair,
    Orphan,
    Retired,
}
impl OperationKind {
    fn name(self) -> &'static str {
        match self {
            Self::Repair => "repair",
            Self::Orphan => "orphan",
            Self::Retired => "retired",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Phase {
    Prepared,
    Quarantined,
    PurgeIntent,
    Completed,
    Restored,
    Cancelled,
}
impl Phase {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "prepared" => Ok(Self::Prepared),
            "quarantined" => Ok(Self::Quarantined),
            "purge_intent" => Ok(Self::PurgeIntent),
            "completed" => Ok(Self::Completed),
            "restored" => Ok(Self::Restored),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(Error::Integrity),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Quarantined => "quarantined",
            Self::PurgeIntent => "purge_intent",
            Self::Completed => "completed",
            Self::Restored => "restored",
            Self::Cancelled => "cancelled",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operation {
    pub id: String,
    pub payload: Payload,
    pub kind: OperationKind,
    pub old: Option<Payload>,
    pub phase: Phase,
    pub created_ms: u64,
    pub updated_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecoveryPage {
    pub operations: Vec<Operation>,
    pub next: Option<String>,
}
type Row = (
    String,
    String,
    i64,
    String,
    Option<String>,
    Option<i64>,
    String,
    i64,
    i64,
);
fn parse(row: Row) -> Result<Operation> {
    let (operation, sha, bytes, kind, old, old_bytes, phase, created, updated) = row;
    id(&operation)?;
    let payload = Payload {
        sha256: sha,
        bytes: unsigned(bytes)?,
    };
    payload.validate()?;
    let old = match (old, old_bytes) {
        (Some(sha), Some(n)) => {
            let p = Payload {
                sha256: sha,
                bytes: unsigned(n)?,
            };
            p.validate()?;
            Some(p)
        }
        (None, None) => None,
        _ => return Err(Error::Integrity),
    };
    let kind = match kind.as_str() {
        "repair" => OperationKind::Repair,
        "orphan" => OperationKind::Orphan,
        "retired" => OperationKind::Retired,
        _ => return Err(Error::Integrity),
    };
    Ok(Operation {
        id: operation,
        payload,
        kind,
        old,
        phase: Phase::parse(&phase)?,
        created_ms: unsigned(created)?,
        updated_ms: unsigned(updated)?,
    })
}
pub(super) async fn check(conn: &mut SqliteConnection, v4: bool) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_recovery")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if n > MAX_ROWS {
        return Err(Error::Limit);
    }
    let bad:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery o WHERE
        (o.kind='repair' AND NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.sha256=o.sha256 AND b.bytes=o.bytes))
        OR (o.kind='orphan' AND o.phase IN ('prepared','quarantined','purge_intent') AND EXISTS(SELECT 1 FROM cas_blob b WHERE b.sha256=o.sha256))
        OR (o.phase IN ('prepared','quarantined','purge_intent') AND EXISTS(SELECT 1 FROM cas_reservation q WHERE q.sha256=o.sha256 AND q.closed_ms IS NULL))
        OR (o.phase IN ('prepared','quarantined','purge_intent') AND EXISTS(SELECT 1 FROM cas_ref r JOIN cas_lease l ON r.scope=l.scope AND r.namespace=l.namespace AND r.id=l.ref_id WHERE r.sha256=o.sha256 AND l.released_ms IS NULL)))")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if bad != 0 {
        return Err(Error::Integrity);
    }
    if v4 {
        let invalid:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery o WHERE o.kind='retired'
            AND (NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.sha256=o.sha256 AND b.bytes=o.bytes AND b.registered_ms<=o.created_ms)
              OR NOT EXISTS(SELECT 1 FROM cas_ref r WHERE r.sha256=o.sha256)
              OR (o.phase IN ('prepared','quarantined','purge_intent','completed') AND (
                  EXISTS(SELECT 1 FROM cas_ref r WHERE r.sha256=o.sha256 AND (r.retired_ms IS NULL OR r.retired_ms>o.created_ms))
                  OR EXISTS(SELECT 1 FROM cas_ref r JOIN cas_lease l ON r.scope=l.scope AND r.namespace=l.namespace AND r.id=l.ref_id
                     WHERE r.sha256=o.sha256 AND (l.released_ms IS NULL OR l.released_ms>o.created_ms))
                  OR EXISTS(SELECT 1 FROM cas_reservation q WHERE q.sha256=o.sha256 AND (q.closed_ms IS NULL OR q.closed_ms>o.created_ms))
              ))))").fetch_one(&mut *conn).await.map_err(db)?;
        if invalid != 0 {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
fn fingerprint(path: &Path, max: u64) -> Result<Option<Payload>> {
    let Some(meta) = regular(path)? else {
        return Ok(None);
    };
    if meta.len() > max {
        return Err(Error::Limit);
    }
    let (bytes, sha256) = copy_hash(File::open(path)?, io::sink(), meta.len(), |_| true)?;
    if bytes != meta.len() {
        return Err(Error::Integrity);
    }
    Ok(Some(Payload { sha256, bytes }))
}
fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path.parent().ok_or(Error::UnsafePath)?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
/// Both locations are in the private locked root. Never overwrite another
/// file; external noncooperating writers and Windows durability unvalidated.
fn move_file(from: &Path, to: &Path, p: &Payload) -> Result<()> {
    verify_file(from, p.bytes, &p.sha256)?;
    if regular(to)?.is_some() {
        return Err(Error::Exists);
    }
    // Windows FlushFileBuffers requires a handle opened with write access.
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    options.write(true);
    options.open(from)?.sync_all()?;
    fs::rename(from, to)?;
    sync_parent(from)?;
    sync_parent(to)?;
    Ok(())
}
impl SharedCas {
    pub(super) async fn require_recovery_idle(&mut self, sha: &str) -> Result<()> {
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=? AND phase IN ('prepared','quarantined','purge_intent'))")
            .bind(sha).fetch_one(&mut self.conn).await.map_err(db)?;
        if n != 0 {
            return Err(Error::Busy);
        }
        let purged:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=? AND kind='retired' AND phase='completed')")
            .bind(sha).fetch_one(&mut self.conn).await.map_err(db)?;
        if purged != 0 {
            return Err(Error::State);
        }
        Ok(())
    }
    pub(super) async fn has_pending_recovery(&mut self) -> Result<bool> {
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE phase IN ('prepared','quarantined','purge_intent'))")
            .fetch_one(&mut self.conn).await.map_err(db)?;
        Ok(n != 0)
    }
    /// Operator-only journal; not a user-facing scope API.
    pub async fn recovery_operation(&mut self, operation: &str) -> Result<Operation> {
        id(operation)?;
        let row:Row=sqlx::query_as("SELECT id,sha256,bytes,kind,old_hash,old_bytes,phase,created_ms,updated_ms FROM cas_recovery WHERE id=?")
            .bind(operation).fetch_optional(&mut self.conn).await.map_err(db)?.ok_or(Error::Missing)?;
        parse(row)
    }
    pub async fn recovery_page(
        &mut self,
        after: Option<&str>,
        limit: u32,
        pending_only: bool,
    ) -> Result<RecoveryPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(a) = after {
            id(a)?;
        }
        let rows:Vec<Row>=sqlx::query_as("SELECT id,sha256,bytes,kind,old_hash,old_bytes,phase,created_ms,updated_ms FROM cas_recovery
            WHERE id>? AND (NOT ? OR phase IN ('prepared','quarantined','purge_intent')) ORDER BY id LIMIT ?")
            .bind(after.unwrap_or("")).bind(pending_only).bind(i64::from(limit)+1).fetch_all(&mut self.conn).await.map_err(db)?;
        let mut operations = rows.into_iter().map(parse).collect::<Result<Vec<_>>>()?;
        let next = if operations.len() > limit as usize {
            let _ = operations.pop();
            operations.last().map(|o| o.id.clone())
        } else {
            None
        };
        Ok(RecoveryPage { operations, next })
    }
    fn recovery_paths(&self, o: &Operation) -> (PathBuf, PathBuf) {
        // Hash arbitrary validated IDs to avoid case-folding aliases.
        let name = digest(o.id.as_bytes());
        (
            self.root
                .join("staging")
                .join(format!("recovery-{name}.old")),
            self.root
                .join("staging")
                .join(format!("recovery-{name}.new")),
        )
    }
    async fn no_holds(&mut self, sha: &str, now_ms: u64) -> Result<()> {
        let now = number(now_ms)?;
        let blocked:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref r JOIN cas_lease l ON r.scope=l.scope AND r.namespace=l.namespace AND r.id=l.ref_id
            WHERE r.sha256=? AND (l.released_ms IS NULL OR l.released_ms>?))
            OR EXISTS(SELECT 1 FROM cas_reservation WHERE sha256=? AND (closed_ms IS NULL OR closed_ms>?))")
            .bind(sha).bind(now).bind(sha).bind(now).fetch_one(&mut self.conn).await.map_err(db)?;
        if blocked != 0 {
            return Err(Error::Busy);
        }
        Ok(())
    }
    async fn clock_ok(&mut self, now_ms: u64) -> Result<()> {
        let last: i64 = sqlx::query_scalar("SELECT observed_ms FROM cas_maintenance")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if number(now_ms)? < last {
            sqlx::query("DELETE FROM cas_mark")
                .execute(&mut self.conn)
                .await
                .map_err(db)?;
            return Err(Error::Stale);
        }
        Ok(())
    }
    async fn insert_intent(
        &mut self,
        operation: &str,
        payload: Payload,
        old: Option<Payload>,
        kind: OperationKind,
        now_ms: u64,
    ) -> Result<Operation> {
        id(operation)?;
        payload.validate()?;
        self.clock_ok(now_ms).await?;
        self.require_recovery_idle(&payload.sha256).await?;
        self.no_holds(&payload.sha256, now_ms).await?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_recovery")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_ROWS {
            return Err(Error::Limit);
        }
        let used: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE id=?)")
            .bind(operation)
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if used != 0 {
            return Err(Error::Exists);
        }
        let o = Operation {
            id: operation.into(),
            payload,
            old,
            kind,
            phase: Phase::Prepared,
            created_ms: now_ms,
            updated_ms: now_ms,
        };
        let (q, stage) = self.recovery_paths(&o);
        if regular(&q)?.is_some() || regular(&stage)?.is_some() {
            return Err(Error::Integrity);
        }
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("UPDATE cas_maintenance SET observed_ms=? WHERE singleton=1")
            .bind(number(now_ms)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("INSERT INTO cas_recovery VALUES(?,?,?,?,?,?,'prepared',?,?)")
            .bind(operation)
            .bind(&o.payload.sha256)
            .bind(number(o.payload.bytes)?)
            .bind(kind.name())
            .bind(o.old.as_ref().map(|p| p.sha256.as_str()))
            .bind(o.old.as_ref().map(|p| number(p.bytes)).transpose()?)
            .bind(number(now_ms)?)
            .bind(number(now_ms)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(o)
    }
    async fn current_operation(&mut self, expected: &Operation, now_ms: u64) -> Result<Operation> {
        self.clock_ok(now_ms).await?;
        let o = self.recovery_operation(&expected.id).await?;
        if o != *expected || now_ms < o.updated_ms {
            return Err(Error::Stale);
        }
        self.no_holds(&o.payload.sha256, now_ms).await?;
        if o.kind == OperationKind::Retired {
            let blocked:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE sha256=? AND (retired_ms IS NULL OR retired_ms>?))")
                .bind(&o.payload.sha256).bind(number(o.created_ms)?).fetch_one(&mut self.conn).await.map_err(db)?;
            if blocked != 0 {
                return Err(Error::Busy);
            }
        }
        Ok(o)
    }
    async fn transition_recovery(
        &mut self,
        o: &Operation,
        phase: Phase,
        now_ms: u64,
    ) -> Result<Operation> {
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("UPDATE cas_maintenance SET observed_ms=? WHERE singleton=1")
            .bind(number(now_ms)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let res = sqlx::query(
            "UPDATE cas_recovery SET phase=?,updated_ms=? WHERE id=? AND phase=? AND updated_ms=?",
        )
        .bind(phase.name())
        .bind(number(now_ms)?)
        .bind(&o.id)
        .bind(o.phase.name())
        .bind(number(o.updated_ms)?)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        if res.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        tx.commit().await.map_err(db)?;
        self.recovery_operation(&o.id).await
    }
    /// Trusted operator selects an existing live reference, never a hash-only
    /// read or authority. Keep any corrupt original; do not mutate DB refs.
    pub async fn prepare_repair(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        operation: &str,
        now_ms: u64,
        max_old_bytes: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let r = self.live(scope, key).await?;
        self.require_recovery_idle(&r.payload.sha256).await?;
        self.no_holds(&r.payload.sha256, now_ms).await?;
        let old = fingerprint(&self.path(&r.payload.sha256)?, max_old_bytes)?;
        if old.as_ref() == Some(&r.payload) {
            return Err(Error::State);
        }
        self.insert_intent(operation, r.payload, old, OperationKind::Repair, now_ms)
            .await
    }
    /// Stage verified replacement. On retry, existing exact stage is reused;
    /// mismatch or cancellation never changes the original blob.
    pub async fn stage_repair(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        limits: Limits,
        source: impl Read,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<()> {
        let o = self.current_operation(expected, now_ms).await?;
        if o.kind != OperationKind::Repair || o.phase != Phase::Prepared {
            return Err(Error::State);
        }
        let (q, stage) = self.recovery_paths(&o);
        if regular(&stage)?.is_some() {
            return verify_file(&stage, o.payload.bytes, &o.payload.sha256);
        }
        // If a prior finish already installed the new bytes, do not stage
        // a second copy: let finish reconcile the existing verified file.
        let path = self.path(&o.payload.sha256)?;
        let max = o
            .old
            .as_ref()
            .map_or(o.payload.bytes, |p| p.bytes.max(o.payload.bytes));
        if fingerprint(&path, max)?.as_ref() == Some(&o.payload) {
            if fingerprint(&q, max)? != o.old {
                return Err(Error::Integrity);
            }
            return Err(Error::State);
        }
        let reserved = self
            .reservation_usage()
            .await?
            .bytes
            .checked_add(self.queue_future_except(None).await?)
            .ok_or(Error::Limit)?;
        let need = reserved.checked_add(o.payload.bytes).ok_or(Error::Limit)?;
        if limits.max_blob_bytes == 0
            || limits.max_library_bytes == 0
            || o.payload.bytes > limits.max_blob_bytes
            || sum(disk_blobs(&self.root)?.values().copied())?
                .checked_add(staging_bytes(&self.root)?)
                .and_then(|n| n.checked_add(need))
                .ok_or(Error::Limit)?
                > limits.max_library_bytes
            || fs2::available_space(&self.root)?
                < need
                    .checked_add(limits.free_margin_bytes)
                    .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        let mut temp = NamedTempFile::new_in(self.root.join("staging"))?;
        let (n, hash) = copy_hash(source, temp.as_file_mut(), o.payload.bytes, progress)?;
        if n != o.payload.bytes || hash != o.payload.sha256 {
            return Err(Error::Integrity);
        }
        publish(temp, &stage)
    }
    /// Resume after any cooperating crash boundary. Only expected exact
    /// fingerprints are accepted. Old corrupt bytes remain in staging.
    pub async fn finish_repair(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.current_operation(expected, now_ms).await?;
        if o.kind != OperationKind::Repair || o.phase != Phase::Prepared {
            return Err(Error::State);
        }
        let path = self.path(&o.payload.sha256)?;
        let (q, stage) = self.recovery_paths(&o);
        let max = o
            .old
            .as_ref()
            .map_or(o.payload.bytes, |p| p.bytes.max(o.payload.bytes));
        let current = fingerprint(&path, max)?;
        let quarantined = fingerprint(&q, max)?;
        if current.as_ref() == Some(&o.payload) {
            // Crash after installing stage, before completing intent.
            if quarantined != o.old || regular(&stage)?.is_some() {
                return Err(Error::Integrity);
            }
        } else {
            verify_file(&stage, o.payload.bytes, &o.payload.sha256)?;
            if current.is_some() {
                if current != o.old || quarantined.is_some() {
                    return Err(Error::Integrity);
                }
                move_file(&path, &q, current.as_ref().ok_or(Error::Integrity)?)?;
            } else if quarantined != o.old {
                return Err(Error::Integrity);
            }
            ensure_dir(path.parent().ok_or(Error::UnsafePath)?)?;
            #[cfg(unix)]
            File::open(self.root.join("blobs"))?.sync_all()?;
            move_file(&stage, &path, &o.payload)?;
        }
        verify_file(&path, o.payload.bytes, &o.payload.sha256)?;
        sync_parent(&path)?;
        sync_parent(&q)?;
        self.transition_recovery(&o, Phase::Completed, now_ms).await
    }
    /// Fresh whole-root grace plan must match at the exact reviewed instant.
    /// This API is exclusively for never-registered orphans.
    pub async fn prepare_orphan(
        &mut self,
        plan: &super::CleanupPlan,
        sha: &str,
        operation: &str,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let fresh = self.cleanup_mark(plan.observed_ms).await?;
        if &fresh != plan {
            return Err(Error::Stale);
        }
        let c = fresh
            .eligible
            .iter()
            .find(|c| c.payload.sha256 == sha)
            .ok_or(Error::Missing)?;
        if c.kind != super::CandidateKind::Unregistered {
            return Err(Error::State);
        }
        self.insert_intent(
            operation,
            c.payload.clone(),
            Some(c.payload.clone()),
            OperationKind::Orphan,
            plan.observed_ms,
        )
        .await
    }
    /// Begin explicit removal of a registered blob only when every reference
    /// is terminal and all scopes/leases/reservations pass the 24h dry run.
    pub async fn prepare_retired(
        &mut self,
        plan: &super::CleanupPlan,
        sha: &str,
        operation: &str,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let fresh = self.cleanup_mark(plan.observed_ms).await?;
        if &fresh != plan {
            return Err(Error::Stale);
        }
        let c = fresh
            .eligible
            .iter()
            .find(|c| c.payload.sha256 == sha)
            .ok_or(Error::Missing)?;
        if c.kind != super::CandidateKind::RetiredOnly {
            return Err(Error::State);
        }
        self.insert_intent(
            operation,
            c.payload.clone(),
            Some(c.payload.clone()),
            OperationKind::Retired,
            plan.observed_ms,
        )
        .await
    }
    pub async fn quarantine_orphan(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Orphan {
            return Err(Error::State);
        }
        self.quarantine_removal(expected, now_ms, confirmed).await
    }
    pub async fn quarantine_retired(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Retired {
            return Err(Error::State);
        }
        self.quarantine_removal(expected, now_ms, confirmed).await
    }
    async fn quarantine_removal(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.current_operation(expected, now_ms).await?;
        if o.kind == OperationKind::Repair || o.phase != Phase::Prepared {
            return Err(Error::State);
        }
        let path = self.path(&o.payload.sha256)?;
        let (q, stage) = self.recovery_paths(&o);
        if regular(&stage)?.is_some() {
            return Err(Error::Integrity);
        }
        let current = fingerprint(&path, o.payload.bytes)?;
        let saved = fingerprint(&q, o.payload.bytes)?;
        match (current.as_ref(), saved.as_ref()) {
            (Some(p), None) if p == &o.payload => move_file(&path, &q, &o.payload)?,
            (None, Some(p)) if p == &o.payload => {} // interrupted after move
            _ => return Err(Error::Integrity),
        }
        sync_parent(&path)?;
        sync_parent(&q)?;
        self.transition_recovery(&o, Phase::Quarantined, now_ms)
            .await
    }
    /// Restore instead of purging, including crash after rename. No reference
    /// created; next cleanup scan starts a fresh grace period.
    pub async fn restore_orphan(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Orphan {
            return Err(Error::State);
        }
        self.restore_removal(expected, now_ms, confirmed).await
    }
    /// Restore bytes only; retired references remain retired.
    pub async fn restore_retired(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Retired {
            return Err(Error::State);
        }
        self.restore_removal(expected, now_ms, confirmed).await
    }
    async fn restore_removal(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.current_operation(expected, now_ms).await?;
        if o.kind == OperationKind::Repair || o.phase != Phase::Quarantined {
            return Err(Error::State);
        }
        let path = self.path(&o.payload.sha256)?;
        let (q, stage) = self.recovery_paths(&o);
        if regular(&stage)?.is_some() {
            return Err(Error::Integrity);
        }
        match (
            fingerprint(&path, o.payload.bytes)?.as_ref(),
            fingerprint(&q, o.payload.bytes)?.as_ref(),
        ) {
            (None, Some(p)) if p == &o.payload => move_file(&q, &path, &o.payload)?,
            (Some(p), None) if p == &o.payload => {}
            _ => return Err(Error::Integrity),
        }
        sync_parent(&path)?;
        sync_parent(&q)?;
        self.transition_recovery(&o, Phase::Restored, now_ms).await
    }
    /// A separate explicit confirmation is mandatory after quarantine.
    /// Durable purge_intent precedes unlink. Recovery may observe absence,
    /// not attest secure erase. This API never removes registered blobs.
    pub async fn purge_orphan(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Orphan {
            return Err(Error::State);
        }
        self.purge_removal(expected, now_ms, confirmed).await
    }
    /// Completion is the immutable physical tombstone; every old reference,
    /// lease and reservation remains in SQLite. No automatic reintroduction.
    pub async fn purge_retired(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if expected.kind != OperationKind::Retired {
            return Err(Error::State);
        }
        self.purge_removal(expected, now_ms, confirmed).await
    }
    async fn purge_removal(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let mut o = self.current_operation(expected, now_ms).await?;
        if o.kind == OperationKind::Repair
            || !matches!(o.phase, Phase::Quarantined | Phase::PurgeIntent)
        {
            return Err(Error::State);
        }
        let path = self.path(&o.payload.sha256)?;
        let (q, stage) = self.recovery_paths(&o);
        if regular(&path)?.is_some() || regular(&stage)?.is_some() {
            return Err(Error::Integrity);
        }
        if o.phase == Phase::Quarantined {
            verify_file(&q, o.payload.bytes, &o.payload.sha256)?;
            o = self
                .transition_recovery(&o, Phase::PurgeIntent, now_ms)
                .await?;
        }
        if regular(&q)?.is_some() {
            verify_file(&q, o.payload.bytes, &o.payload.sha256)?;
            fs::remove_file(&q)?;
        }
        sync_parent(&q)?;
        if regular(&q)?.is_some() {
            return Err(Error::Integrity);
        }
        self.transition_recovery(&o, Phase::Completed, now_ms).await
    }
    /// Cancel only an untouched intent. If bytes have been moved or staged,
    /// explicitly finish/reconcile instead of discarding evidence.
    pub async fn cancel_recovery(
        &mut self,
        expected: &Operation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<Operation> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.current_operation(expected, now_ms).await?;
        if o.phase != Phase::Prepared {
            return Err(Error::State);
        }
        let path = self.path(&o.payload.sha256)?;
        let (q, stage) = self.recovery_paths(&o);
        if regular(&q)?.is_some() || regular(&stage)?.is_some() {
            return Err(Error::State);
        }
        if fingerprint(&path, o.old.as_ref().map_or(0, |p| p.bytes))? != o.old {
            return Err(Error::Integrity);
        }
        self.transition_recovery(&o, Phase::Cancelled, now_ms).await
    }
}
