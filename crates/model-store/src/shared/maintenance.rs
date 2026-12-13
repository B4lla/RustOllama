//! Trusted operator maintenance of the isolated CAS. Dry-run only here; no OS
//! reservation, authentication, runtime lease proof or background timer.
use super::{
    Error, Limits, MAX_ROWS, Payload, Receipt, RefKey, Result, Scope, SharedCas, db, digest,
    disk_blobs, id, number, staging_bytes, sum, unsigned,
};
use serde::Serialize;
use sqlx::{Connection, SqliteConnection};
use std::{
    fs::File,
    io::{self, Read},
};
pub const GRACE_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reservation {
    pub id: String,
    pub key: RefKey,
    pub payload: Payload,
    pub scope_sha256: String,
    pub created_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReservationUsage {
    pub active: u64,
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CandidateKind {
    Unregistered,
    RetiredOnly,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupCandidate {
    pub payload: Payload,
    pub kind: CandidateKind,
    pub first_seen_ms: u64,
    pub eligible_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupPlan {
    pub observed_ms: u64,
    pub waiting: u64,
    pub eligible: Vec<CleanupCandidate>,
    pub next_wall_ms: Option<u64>,
    pub eligible_bytes: u64,
    pub deletion_authorized: bool,
    pub plan_sha256: String,
}
pub(super) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let (clock,marks,res):(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM cas_maintenance),(SELECT count(*) FROM cas_mark),(SELECT count(*) FROM cas_reservation)")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if clock != 1 || marks > MAX_ROWS || res > MAX_ROWS {
        return Err(Error::Integrity);
    }
    let scopes: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT scope FROM cas_reservation LIMIT 16385")
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
    for s in scopes {
        let decoded: Scope = serde_json::from_str(&s).map_err(|_| Error::Integrity)?;
        if decoded.key().map_err(|_| Error::Integrity)? != s {
            return Err(Error::Integrity);
        }
    }
    let bad:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_mark WHERE first_seen_ms>(SELECT observed_ms FROM cas_maintenance))
        OR EXISTS(SELECT 1 FROM cas_reservation q JOIN cas_ref r ON q.scope=r.scope AND q.namespace=r.namespace AND q.ref_id=r.id
            WHERE q.closed_ms IS NULL)
        OR EXISTS(SELECT 1 FROM cas_reservation q WHERE q.outcome='consumed' AND NOT EXISTS(
            SELECT 1 FROM cas_ref r JOIN cas_blob b USING(sha256) WHERE r.scope=q.scope AND r.namespace=q.namespace AND r.id=q.ref_id
            AND r.sha256=q.sha256 AND b.bytes=q.bytes AND r.created_ms=q.closed_ms))")
        .fetch_one(&mut *conn).await.map_err(db)?;
    if bad != 0 {
        return Err(Error::Integrity);
    }
    Ok(())
}
impl SharedCas {
    pub async fn reservation_usage(&mut self) -> Result<ReservationUsage> {
        let rows: Vec<i64> = sqlx::query_scalar(
            "SELECT bytes FROM cas_reservation WHERE closed_ms IS NULL LIMIT 16385",
        )
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        if rows.len() > MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        let mut bytes = 0_u64;
        for n in &rows {
            bytes = bytes.checked_add(unsigned(*n)?).ok_or(Error::Limit)?;
        }
        Ok(ReservationUsage {
            active: rows.len() as u64,
            bytes,
        })
    }
    pub(super) async fn active_reservation(
        &mut self,
        scope: &Scope,
        key: &RefKey,
    ) -> Result<Option<Reservation>> {
        let scope_key = scope.key()?;
        key.validate()?;
        let row:Option<(String,String,i64,i64)>=sqlx::query_as("SELECT id,sha256,bytes,created_ms FROM cas_reservation WHERE scope=? AND namespace=? AND ref_id=? AND closed_ms IS NULL")
            .bind(&scope_key).bind(key.namespace.as_str()).bind(&key.id).fetch_optional(&mut self.conn).await.map_err(db)?;
        row.map(|(id, sha, bytes, created)| {
            let payload = Payload {
                sha256: sha,
                bytes: unsigned(bytes)?,
            };
            payload.validate()?;
            Ok(Reservation {
                id,
                key: key.clone(),
                payload,
                scope_sha256: digest(scope_key.as_bytes()),
                created_ms: unsigned(created)?,
            })
        })
        .transpose()
    }
    /// Persistent logical capacity reservation for a new immutable ref.
    /// No implicit expiry: crash preserves reservation until explicit review.
    pub async fn reserve(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        reservation_id: &str,
        payload: &Payload,
        now_ms: u64,
        limits: Limits,
    ) -> Result<Reservation> {
        id(reservation_id)?;
        key.validate()?;
        payload.validate()?;
        let scope_key = scope.key()?;
        self.require_recovery_idle(&payload.sha256).await?;
        if self.lookup(scope, key).await?.is_some()
            || self.active_reservation(scope, key).await?.is_some()
        {
            return Err(Error::Exists);
        }
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_reservation")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if rows >= MAX_ROWS {
            return Err(Error::Limit);
        }
        let used: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM cas_reservation WHERE scope=? AND id=?)",
        )
        .bind(&scope_key)
        .bind(reservation_id)
        .fetch_one(&mut self.conn)
        .await
        .map_err(db)?;
        if used != 0 {
            return Err(Error::Exists);
        }
        let active = self
            .reservation_usage()
            .await?
            .bytes
            .checked_add(self.queue_future_except(None).await?)
            .ok_or(Error::Limit)?;
        let need = active.checked_add(payload.bytes).ok_or(Error::Limit)?;
        let physical = sum(disk_blobs(&self.root)?.values().copied())?;
        if limits.max_blob_bytes == 0
            || limits.max_library_bytes == 0
            || payload.bytes > limits.max_blob_bytes
            || physical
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
        sqlx::query("INSERT INTO cas_reservation VALUES(?,?,?,?,?,?,?,NULL,NULL)")
            .bind(&scope_key)
            .bind(reservation_id)
            .bind(key.namespace.as_str())
            .bind(&key.id)
            .bind(&payload.sha256)
            .bind(number(payload.bytes)?)
            .bind(number(now_ms)?)
            .execute(&mut self.conn)
            .await
            .map_err(db)?;
        Ok(Reservation {
            id: reservation_id.into(),
            key: key.clone(),
            payload: payload.clone(),
            scope_sha256: digest(scope_key.as_bytes()),
            created_ms: now_ms,
        })
    }
    pub async fn reserved_put(
        &mut self,
        scope: &Scope,
        res: &Reservation,
        now_ms: u64,
        limits: Limits,
        source: impl Read,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        if self.active_reservation(scope, &res.key).await?.as_ref() != Some(res) {
            return Err(Error::Stale);
        }
        self.put_inner(
            scope,
            &res.key,
            &res.payload,
            now_ms,
            limits,
            Some(res),
            None,
            source,
            progress,
        )
        .await
    }
    /// Cancel only the exact active reservation. Nothing is physically removed.
    pub async fn cancel_reservation(
        &mut self,
        scope: &Scope,
        res: &Reservation,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed || now_ms < res.created_ms {
            return Err(Error::State);
        }
        if self.active_reservation(scope, &res.key).await?.as_ref() != Some(res) {
            return Err(Error::Stale);
        }
        let result=sqlx::query("UPDATE cas_reservation SET closed_ms=?,outcome='cancelled' WHERE scope=? AND id=? AND closed_ms IS NULL")
            .bind(number(now_ms)?).bind(scope.key()?).bind(&res.id).execute(&mut self.conn).await.map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Whole-root operator-only dry run. First observation starts grace;
    /// never derive age from a supplied creation timestamp or filesystem mtime.
    /// Hash every unprotected candidate, not live model blobs. No deletion.
    /// A broken inventory or backwards clock clears marks before returning.
    pub async fn cleanup_mark(&mut self, now_ms: u64) -> Result<CleanupPlan> {
        self.cleanup_mark_cancellable(now_ms, |_, _| true).await
    }
    /// Per-blob progress and cancellation. A partial scan does not advance
    /// the persisted clock or issue a plan. Restart with fresh observations.
    pub async fn cleanup_mark_cancellable(
        &mut self,
        now_ms: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<CleanupPlan> {
        if self.has_pending_recovery().await? {
            return Err(Error::Busy);
        }
        let now = number(now_ms)?;
        let last: i64 = sqlx::query_scalar("SELECT observed_ms FROM cas_maintenance")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if now < last {
            sqlx::query("DELETE FROM cas_mark")
                .execute(&mut self.conn)
                .await
                .map_err(db)?;
            return Err(Error::Stale);
        }
        let observed = self.maintenance_inventory().await;
        let inventory = match observed {
            Ok(i) if i.missing_or_wrong_size.is_empty() => i,
            _ => {
                sqlx::query("DELETE FROM cas_mark")
                    .execute(&mut self.conn)
                    .await
                    .map_err(db)?;
                return Err(Error::Integrity);
            }
        };
        // A future lifecycle timestamp cannot establish that a reference,
        // lease or reservation has already ended at the observed time.
        let disk = match disk_blobs(&self.root) {
            Ok(d) => d,
            Err(e) => {
                sqlx::query("DELETE FROM cas_mark")
                    .execute(&mut self.conn)
                    .await
                    .map_err(db)?;
                return Err(e);
            }
        };
        let protected:Vec<String>=sqlx::query_scalar("SELECT sha256 FROM cas_ref WHERE retired_ms IS NULL OR retired_ms>?
            UNION SELECT r.sha256 FROM cas_lease l JOIN cas_ref r ON l.scope=r.scope AND l.namespace=r.namespace AND l.ref_id=r.id
                WHERE l.released_ms IS NULL OR l.released_ms>?
            UNION SELECT sha256 FROM cas_reservation WHERE closed_ms IS NULL OR closed_ms>?
            UNION SELECT sha256 FROM cas_blob b WHERE registered_ms>? OR NOT EXISTS(SELECT 1 FROM cas_ref r WHERE r.sha256=b.sha256)")
            .bind(now).bind(now).bind(now).bind(now).fetch_all(&mut self.conn).await.map_err(db)?;
        let protected: std::collections::BTreeSet<_> = protected.into_iter().collect();
        let orphan: std::collections::BTreeSet<_> = inventory
            .unregistered
            .iter()
            .map(|p| p.sha256.as_str())
            .collect();
        let mut candidates = Vec::new();
        for (sha, bytes) in disk {
            if protected.contains(&sha) {
                continue;
            }
            let index = candidates.len();
            let verified = (|| -> Result<()> {
                let path = self.path(&sha)?;
                if super::existing(&path)?.len() != bytes {
                    return Err(Error::Integrity);
                }
                let (n, hash) =
                    super::copy_hash(File::open(path)?, io::sink(), bytes, |n| progress(index, n))?;
                if n != bytes || hash != sha {
                    return Err(Error::Integrity);
                }
                Ok(())
            })();
            if let Err(e) = verified {
                // Conservative: a cancelled/incomplete observation cannot
                // carry forward evidence of an uninterrupted grace period.
                sqlx::query("DELETE FROM cas_mark")
                    .execute(&mut self.conn)
                    .await
                    .map_err(db)?;
                return Err(e);
            }
            let registered = !orphan.contains(sha.as_str());
            candidates.push((Payload { sha256: sha, bytes }, registered));
        }
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("UPDATE cas_maintenance SET observed_ms=? WHERE singleton=1")
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let old: Vec<String> = sqlx::query_scalar("SELECT sha256 FROM cas_mark ORDER BY sha256")
            .fetch_all(&mut *tx)
            .await
            .map_err(db)?;
        let present: std::collections::BTreeSet<_> =
            candidates.iter().map(|(p, _)| p.sha256.as_str()).collect();
        for sha in old {
            if !present.contains(sha.as_str()) {
                sqlx::query("DELETE FROM cas_mark WHERE sha256=?")
                    .bind(sha)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        let mut eligible = Vec::new();
        let mut waiting = 0_u64;
        let mut next = None;
        for (payload, registered) in candidates {
            sqlx::query("INSERT INTO cas_mark VALUES(?,?,?,?) ON CONFLICT(sha256) DO UPDATE SET bytes=excluded.bytes,
                registered=excluded.registered,first_seen_ms=excluded.first_seen_ms WHERE cas_mark.bytes<>excluded.bytes OR cas_mark.registered<>excluded.registered")
                .bind(&payload.sha256).bind(number(payload.bytes)?).bind(registered).bind(now).execute(&mut *tx).await.map_err(db)?;
            let first: i64 =
                sqlx::query_scalar("SELECT first_seen_ms FROM cas_mark WHERE sha256=?")
                    .bind(&payload.sha256)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db)?;
            let first = unsigned(first)?;
            let at = first.checked_add(GRACE_MS).ok_or(Error::Limit)?;
            if at <= now_ms {
                eligible.push(CleanupCandidate {
                    payload,
                    kind: if registered {
                        CandidateKind::RetiredOnly
                    } else {
                        CandidateKind::Unregistered
                    },
                    first_seen_ms: first,
                    eligible_ms: at,
                });
            } else {
                waiting += 1;
                next = Some(next.map_or(at, |n: u64| n.min(at)));
            }
        }
        let eligible_bytes = sum(eligible.iter().map(|c| c.payload.bytes))?;
        let plan_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-cas-cleanup-v1",
            now_ms,
            waiting,
            &eligible,
            next,
        ))?);
        tx.commit().await.map_err(db)?;
        Ok(CleanupPlan {
            observed_ms: now_ms,
            waiting,
            eligible,
            next_wall_ms: next,
            eligible_bytes,
            deletion_authorized: false,
            plan_sha256,
        })
    }
}
