//! Logical selection in a separate locked CAS control root. No actual model
//! loader routing, distributed transaction, authorization or physical fencing.
use super::{CatalogRevision, load};
use crate::shared::{Error, MAX_ROWS, Result, Scope, SharedCas, db, digest, number, unsigned};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use std::{collections::BTreeSet, fs::File, io};

const MAX_SELECTIONS: usize = 4096;
const MAX_RECORD: usize = 16384;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryEndpoint {
    pub root_sha256: String,
    pub revision: CatalogRevision,
    pub references: usize,
    pub distinct_blobs: usize,
    pub verified_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectionAction {
    Initialize,
    Switch,
    Rollback,
    Refresh,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionPlan {
    pub scope_sha256: String,
    pub expected_sha256: Option<String>,
    pub sequence: u64,
    pub action: SelectionAction,
    pub from: Option<LibraryEndpoint>,
    pub target: LibraryEndpoint,
    pub recorded_ms: u64,
    pub rollback_to: Option<u64>,
    pub plan_sha256: String,
    pub runtime_routing_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibrarySelection {
    pub plan: SelectionPlan,
    pub selection_sha256: String,
}
fn root_hash(cas: &SharedCas) -> String {
    // Local platform path binding, not portable identity or authentication.
    digest(cas.root.as_os_str().as_encoded_bytes())
}
fn distinct(a: &SharedCas, b: &SharedCas) -> Result<()> {
    if a.root.starts_with(&b.root) || b.root.starts_with(&a.root) {
        return Err(Error::UnsafePath);
    }
    Ok(())
}
fn plan_hash(p: &SelectionPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-selection-v1",
        &p.scope_sha256,
        &p.expected_sha256,
        p.sequence,
        p.action,
        &p.from,
        &p.target,
        p.recorded_ms,
        p.rollback_to,
        p.runtime_routing_authorized,
    ))?))
}
fn endpoint_ok(e: &LibraryEndpoint, scope: &str) -> Result<()> {
    crate::require_id(&e.root_sha256)?;
    crate::require_id(&e.revision.activation_sha256)?;
    if let Some(h) = &e.revision.head.sha256 {
        crate::require_id(h)?;
    }
    if let Some(h) = &e.revision.membership_sha256 {
        crate::require_id(h)?;
    }
    if e.revision.scope_sha256 != scope
        || e.revision.head.generation > 4096
        || (e.revision.head.generation > 0 && e.revision.head.sha256.is_none())
        || e.references > MAX_ROWS as usize
        || e.distinct_blobs > e.references
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn validate(p: &SelectionPlan, history: &[LibrarySelection], scope: &str) -> Result<()> {
    let last = history.last();
    if p.scope_sha256 != scope
        || p.runtime_routing_authorized
        || p.plan_sha256 != plan_hash(p)?
        || p.sequence != history.len() as u64 + 1
        || p.expected_sha256.as_ref() != last.map(|x| &x.selection_sha256)
        || last.is_some_and(|x| p.recorded_ms < x.plan.recorded_ms)
    {
        return Err(Error::Stale);
    }
    endpoint_ok(&p.target, scope)?;
    if let Some(e) = &p.from {
        endpoint_ok(e, scope)?;
    }
    match (p.action, last, p.from.as_ref(), p.rollback_to) {
        (SelectionAction::Initialize, None, None, None) => {}
        (SelectionAction::Switch, Some(old), Some(from), None)
            if from == &old.plan.target && from.root_sha256 != p.target.root_sha256 => {}
        (SelectionAction::Refresh, Some(old), Some(from), None)
            if from == &old.plan.target
                && from.root_sha256 == p.target.root_sha256
                && from.revision.activation_sha256 == p.target.revision.activation_sha256
                && from.revision != p.target.revision => {}
        (SelectionAction::Rollback, Some(old), Some(from), Some(seq))
            if from == &old.plan.target
                && from.root_sha256 != p.target.root_sha256
                && seq > 0
                && seq < old.plan.sequence
                && history
                    .get((seq - 1) as usize)
                    .is_some_and(|x| x.plan.target == p.target) => {}
        _ => return Err(Error::State),
    }
    Ok(())
}
async fn history(conn: &mut SqliteConnection, scope: &str) -> Result<Vec<LibrarySelection>> {
    let rows: Vec<(i64, Option<String>, String, i64, String)> = sqlx::query_as(
        "SELECT sequence,previous_sha256,sha256,recorded_ms,record_json
        FROM cas_library_selection WHERE scope=? ORDER BY sequence LIMIT 4097",
    )
    .bind(scope)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    if rows.len() > MAX_SELECTIONS {
        return Err(Error::Limit);
    }
    let mut result = Vec::new();
    for (seq, prev, hash, at, raw) in rows {
        if raw.len() > MAX_RECORD || digest(raw.as_bytes()) != hash {
            return Err(Error::Integrity);
        }
        let p: SelectionPlan = serde_json::from_str(&raw)?;
        if p.sequence != unsigned(seq)?
            || p.expected_sha256 != prev
            || p.recorded_ms != unsigned(at)?
        {
            return Err(Error::Integrity);
        }
        validate(&p, &result, &digest(scope.as_bytes()))?;
        result.push(LibrarySelection {
            plan: p,
            selection_sha256: hash,
        });
    }
    Ok(result)
}
pub(in crate::shared) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_library_selection")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if n > MAX_ROWS {
        return Err(Error::Limit);
    }
    let scopes: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT scope FROM cas_library_selection")
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
    for s in scopes {
        let decoded: Scope = serde_json::from_str(&s)?;
        if decoded.key()? != s {
            return Err(Error::Integrity);
        }
        history(conn, &s).await?;
    }
    Ok(())
}
async fn observe(
    cas: &mut SharedCas,
    scope: &Scope,
    expected: &CatalogRevision,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<LibraryEndpoint> {
    let current = load(&mut cas.conn, &scope.key()?)
        .await?
        .ok_or(Error::Missing)?;
    if &current.revision() != expected {
        return Err(Error::Stale);
    }
    let mut seen = BTreeSet::new();
    let mut total = 0_u64;
    for (i, ((ns, id), (payload, created))) in current.members.iter().enumerate() {
        let namespace = match ns.as_str() {
            "model" => crate::shared::Namespace::Model,
            "artifact" => crate::shared::Namespace::Artifact,
            _ => return Err(Error::Integrity),
        };
        let key = crate::shared::RefKey {
            namespace,
            id: id.clone(),
        };
        let r = cas.live(scope, &key).await?;
        if r.payload != *payload || r.created_ms != *created {
            return Err(Error::Integrity);
        }
        cas.require_recovery_idle(&payload.sha256).await?;
        if !progress(i, 0) {
            return Err(Error::Cancelled);
        }
        if seen.insert(payload.sha256.clone()) {
            let path = cas.path(&payload.sha256)?;
            if crate::existing(&path)?.len() != payload.bytes {
                return Err(Error::Integrity);
            }
            let (n, hash) = crate::copy_hash(File::open(path)?, io::sink(), payload.bytes, |n| {
                progress(i, n)
            })?;
            if n != payload.bytes || hash != payload.sha256 {
                return Err(Error::Integrity);
            }
            total = total.checked_add(n).ok_or(Error::Limit)?;
        }
    }
    // No selection of an empty catalog; no inference readiness claim.
    if !current.members.keys().any(|(ns, _)| ns == "model") {
        return Err(Error::State);
    }
    Ok(LibraryEndpoint {
        root_sha256: root_hash(cas),
        revision: expected.clone(),
        references: current.members.len(),
        distinct_blobs: seen.len(),
        verified_bytes: total,
    })
}
impl SharedCas {
    pub async fn library_selection(&mut self, scope: &Scope) -> Result<Option<LibrarySelection>> {
        Ok(history(&mut self.conn, &scope.key()?).await?.pop())
    }
    /// Coordinator root must be separate from both libraries. Switch and
    /// rollback revalidate both pinned endpoints. Refresh explicitly accepts
    /// a new revision of the same activated root; no implicit refresh.
    pub async fn preview_library_selection(
        &mut self,
        scope: &Scope,
        expected: Option<&LibrarySelection>,
        action: SelectionAction,
        active: Option<&mut SharedCas>,
        target: &mut SharedCas,
        target_revision: &CatalogRevision,
        rollback_to: Option<u64>,
        at: u64,
        mut progress: impl FnMut(bool, usize, u64) -> bool,
    ) -> Result<SelectionPlan> {
        distinct(self, target)?;
        let key = scope.key()?;
        let hist = history(&mut self.conn, &key).await?;
        if hist.last() != expected {
            return Err(Error::Stale);
        }
        let from = hist.last().map(|x| x.plan.target.clone());
        match (action, active, from.as_ref()) {
            (SelectionAction::Initialize, None, None) => {}
            (SelectionAction::Refresh, None, Some(old)) if old.root_sha256 == root_hash(target) => {
            }
            (SelectionAction::Switch | SelectionAction::Rollback, Some(active), Some(old)) => {
                distinct(self, active)?;
                distinct(active, target)?;
                if root_hash(active) != old.root_sha256
                    || observe(active, scope, &old.revision, |i, n| progress(false, i, n)).await?
                        != *old
                {
                    return Err(Error::Stale);
                }
            }
            _ => return Err(Error::State),
        }
        let endpoint = observe(target, scope, target_revision, |i, n| progress(true, i, n)).await?;
        let mut p = SelectionPlan {
            scope_sha256: digest(key.as_bytes()),
            expected_sha256: hist.last().map(|x| x.selection_sha256.clone()),
            sequence: hist.len() as u64 + 1,
            action,
            from,
            target: endpoint,
            recorded_ms: at,
            rollback_to,
            plan_sha256: String::new(),
            runtime_routing_authorized: false,
        };
        p.plan_sha256 = plan_hash(&p)?;
        validate(&p, &hist, &p.scope_sha256)?;
        if hist.len() >= MAX_SELECTIONS {
            return Err(Error::Limit);
        }
        Ok(p)
    }
    pub async fn select_library(
        &mut self,
        scope: &Scope,
        expected: &SelectionPlan,
        active: Option<&mut SharedCas>,
        target: &mut SharedCas,
        confirmed: bool,
        progress: impl FnMut(bool, usize, u64) -> bool,
    ) -> Result<LibrarySelection> {
        if !confirmed {
            return Err(Error::State);
        }
        let old = self.library_selection(scope).await?;
        let fresh = self
            .preview_library_selection(
                scope,
                old.as_ref(),
                expected.action,
                active,
                target,
                &expected.target.revision,
                expected.rollback_to,
                expected.recorded_ms,
                progress,
            )
            .await?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_library_selection")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_ROWS {
            return Err(Error::Limit);
        }
        let raw = serde_json::to_string(&fresh)?;
        if raw.len() > MAX_RECORD {
            return Err(Error::Limit);
        }
        let hash = digest(raw.as_bytes());
        let key = scope.key()?;
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_library_selection VALUES(?,?,?,?,?,?)")
            .bind(&key)
            .bind(number(fresh.sequence)?)
            .bind(fresh.expected_sha256.as_deref())
            .bind(&hash)
            .bind(number(fresh.recorded_ms)?)
            .bind(raw)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let result = history(&mut tx, &key)
            .await?
            .pop()
            .ok_or(Error::Integrity)?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
}
