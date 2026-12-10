//! Explicit metadata reconciliation after content admission. Source lineage is
//! archived as a bounded observation, not spliced into the destination chain.
use super::{CatalogRevision, Loaded, MAX_EVENT, SharedCatalogView, check_member_targets, load};
use crate::catalog::{Change, ReferenceEvent};
use crate::shared::{Error, MAX_ROWS, Result, Scope, SharedCas, db, digest, number, unsigned};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use std::collections::BTreeSet;

const MAX_CHOICES: usize = 64;
const MAX_ARCHIVE: usize = 8 * 1024 * 1024;
const MAX_RECEIPTS: i64 = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MetadataKind {
    Tag,
    Pin,
    Hold,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum MetadataAction {
    KeepDestination,
    AdoptSource,
    Rename(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataChoice {
    pub kind: MetadataKind,
    pub source_name: String,
    pub action: MetadataAction,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataDecision {
    pub choice: MetadataChoice,
    pub source_manifest: String,
    pub destination_manifest: Option<String>,
    pub destination_identity_used: bool,
    pub change: Option<Change>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataPlan {
    pub source: CatalogRevision,
    pub destination: CatalogRevision,
    pub recorded_ms: u64,
    pub decisions: Vec<MetadataDecision>,
    pub source_lineage_sha256: String,
    pub plan_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    seed_json: String,
    events: Vec<String>,
    admissions: Vec<(i64, i64, Option<String>, String, i64, String)>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    plan: MetadataPlan,
    lineage: Archive,
    events: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetadataReceipt {
    pub plan_sha256: String,
    pub record_sha256: String,
    pub source_lineage_sha256: String,
    pub first_generation: u64,
    pub last_generation: u64,
    pub view: SharedCatalogView,
    pub source_retained: bool,
    pub runtime_leases_transferred: bool,
}
fn plan_hash(p: &MetadataPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-metadata-plan-v1",
        &p.source,
        &p.destination,
        p.recorded_ms,
        &p.decisions,
        &p.source_lineage_sha256,
    ))?))
}
async fn archive(conn: &mut SqliteConnection, scope: &str) -> Result<Archive> {
    // Bound aggregate UTF-8 bytes before materializing the archive.
    let bytes:i64=sqlx::query_scalar("SELECT length(CAST(seed_json AS BLOB))+
        coalesce((SELECT sum(length(CAST(event_json AS BLOB))) FROM cas_catalog_event WHERE scope=c.scope),0)+
        coalesce((SELECT sum(length(CAST(batch_json AS BLOB))) FROM cas_catalog_admission WHERE scope=c.scope),0)
        FROM cas_catalog c WHERE scope=?").bind(scope).fetch_one(&mut *conn).await.map_err(db)?;
    if unsigned(bytes)? > MAX_ARCHIVE as u64 {
        return Err(Error::Limit);
    }
    let seed_json = sqlx::query_scalar("SELECT seed_json FROM cas_catalog WHERE scope=?")
        .bind(scope)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    let events = sqlx::query_scalar(
        "SELECT event_json FROM cas_catalog_event WHERE scope=? ORDER BY generation LIMIT 4097",
    )
    .bind(scope)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    let admissions=sqlx::query_as("SELECT sequence,event_generation,previous_sha256,sha256,recorded_ms,batch_json FROM cas_catalog_admission WHERE scope=? ORDER BY sequence LIMIT 4097")
        .bind(scope).fetch_all(&mut *conn).await.map_err(db)?;
    let a = Archive {
        seed_json,
        events,
        admissions,
    };
    if serde_json::to_vec(&a)?.len() > MAX_ARCHIVE {
        return Err(Error::Limit);
    }
    Ok(a)
}
fn source_target(src: &Loaded, kind: MetadataKind, name: &str) -> Result<String> {
    let s = src.state.catalog_snapshot();
    match kind {
        MetadataKind::Tag => s
            .tags
            .get(name)
            .and_then(|v| v.last())
            .map(|v| v.manifest.clone()),
        MetadataKind::Pin => s.pins.get(name).cloned(),
        MetadataKind::Hold => s.holds.get(name).cloned(),
    }
    .ok_or(Error::Missing)
}
fn target(dst: &Loaded, kind: MetadataKind, name: &str) -> (Option<String>, bool) {
    let s = dst.state.catalog_snapshot();
    match kind {
        MetadataKind::Tag => (
            s.tags
                .get(name)
                .and_then(|v| v.last())
                .map(|v| v.manifest.clone()),
            false,
        ),
        MetadataKind::Pin => (
            s.pins.get(name).cloned(),
            dst.state.catalog_identity_used(name, true),
        ),
        MetadataKind::Hold => (
            s.holds.get(name).cloned(),
            dst.state.catalog_identity_used(name, false),
        ),
    }
}
async fn review(
    src: &mut SharedCas,
    dst: &mut SharedCas,
    scope: &Scope,
    source: &CatalogRevision,
    destination: &CatalogRevision,
    choices: &[MetadataChoice],
    at: u64,
) -> Result<(MetadataPlan, Archive, Vec<String>)> {
    if src.root.starts_with(&dst.root) || dst.root.starts_with(&src.root) {
        return Err(Error::UnsafePath);
    }
    if choices.is_empty() || choices.len() > MAX_CHOICES {
        return Err(Error::Limit);
    }
    let scope_key = scope.key()?;
    let a = load(&mut src.conn, &scope_key)
        .await?
        .ok_or(Error::Missing)?;
    let mut b = load(&mut dst.conn, &scope_key)
        .await?
        .ok_or(Error::Missing)?;
    if &a.revision() != source || &b.revision() != destination || at < a.last_ms || at < b.last_ms {
        return Err(Error::Stale);
    }
    let mut decisions = Vec::new();
    let mut events = Vec::new();
    let mut names = BTreeSet::new();
    let mut destinations = BTreeSet::new();
    let mut verified = BTreeSet::new();
    for choice in choices {
        if !names.insert((choice.kind, choice.source_name.clone())) {
            return Err(Error::Exists);
        }
        let manifest = source_target(&a, choice.kind, &choice.source_name)?;
        let name = match &choice.action {
            MetadataAction::Rename(n) => n.as_str(),
            _ => choice.source_name.as_str(),
        };
        // Choices cannot depend on ordering or overwrite another choice's name.
        if !destinations.insert((choice.kind, name.to_owned())) {
            return Err(Error::Exists);
        }
        let (old, used) = target(&b, choice.kind, name);
        let change = match &choice.action {
            MetadataAction::KeepDestination => None,
            MetadataAction::Rename(_) if old.is_some() || used => return Err(Error::Exists),
            MetadataAction::AdoptSource if old.as_deref() == Some(manifest.as_str()) => None,
            _ => Some(match choice.kind {
                MetadataKind::Tag => Change::SetTag {
                    tag: name.into(),
                    expected: old.clone(),
                    manifest: manifest.clone(),
                },
                // Pin/hold identities cannot be reused or silently released.
                MetadataKind::Pin if !used => Change::Pin {
                    key: name.into(),
                    manifest: manifest.clone(),
                },
                MetadataKind::Hold if !used => Change::Hold {
                    key: name.into(),
                    manifest: manifest.clone(),
                },
                _ => return Err(Error::Exists),
            }),
        };
        if let Some(c) = &change {
            if verified.insert(manifest.clone()) {
                // Require both catalogs to have admitted the exact model pair.
                for (ns, id) in [
                    ("model", manifest.clone()),
                    ("artifact", format!("manifest-{manifest}")),
                ] {
                    let k = (ns.to_owned(), id);
                    let x = a.members.get(&k).ok_or(Error::Integrity)?;
                    let y = b.members.get(&k).ok_or(Error::Missing)?;
                    if x.0 != y.0 {
                        return Err(Error::Integrity);
                    }
                }
                src.verify_catalog_model(scope, &manifest).await?;
                dst.verify_catalog_model(scope, &manifest).await?;
            }
            let raw = b.state.append_catalog_event(c.clone())?;
            if raw.len() > MAX_EVENT {
                return Err(Error::Limit);
            }
            check_member_targets(&b.state, &b.members)?;
            events.push(raw);
        }
        decisions.push(MetadataDecision {
            choice: choice.clone(),
            source_manifest: manifest,
            destination_manifest: old,
            destination_identity_used: used,
            change,
        });
    }
    // A pure no-op is reported by preview but does not create an audit row.
    let lineage = archive(&mut src.conn, &scope_key).await?;
    let lineage_hash = digest(&serde_json::to_vec(&lineage)?);
    let mut p = MetadataPlan {
        source: source.clone(),
        destination: destination.clone(),
        recorded_ms: at,
        decisions,
        source_lineage_sha256: lineage_hash,
        plan_sha256: String::new(),
    };
    p.plan_sha256 = plan_hash(&p)?;
    Ok((p, lineage, events))
}
async fn verify_record(
    conn: &mut SqliteConnection,
    scope: &str,
    plan_hash_db: &str,
    first: i64,
    last: i64,
    hash: &str,
    raw: &str,
) -> Result<Record> {
    if raw.len() > MAX_ARCHIVE || digest(raw.as_bytes()) != hash {
        return Err(Error::Integrity);
    }
    let r: Record = serde_json::from_str(raw)?;
    if r.plan.plan_sha256 != plan_hash_db
        || plan_hash(&r.plan)? != plan_hash_db
        || r.plan.source.scope_sha256 != digest(scope.as_bytes())
        || r.plan.destination.scope_sha256 != digest(scope.as_bytes())
        || digest(&serde_json::to_vec(&r.lineage)?) != r.plan.source_lineage_sha256
        || r.events.is_empty()
        || r.events.len() > MAX_CHOICES
        || r.plan.decisions.len() > MAX_CHOICES
        || unsigned(first)?
            != r.plan
                .destination
                .head
                .generation
                .checked_add(1)
                .ok_or(Error::Limit)?
        || last.checked_sub(first).and_then(|n| n.checked_add(1))
            != Some(number(r.events.len() as u64)?)
    {
        return Err(Error::Integrity);
    }
    let rows:Vec<(i64,String,i64)>=sqlx::query_as("SELECT generation,event_json,recorded_ms FROM cas_catalog_event WHERE scope=? AND generation BETWEEN ? AND ? ORDER BY generation")
        .bind(scope).bind(first).bind(last).fetch_all(&mut *conn).await.map_err(db)?;
    let changes: Vec<_> = r
        .plan
        .decisions
        .iter()
        .filter_map(|d| d.change.as_ref())
        .collect();
    if rows.len() != r.events.len() || changes.len() != r.events.len() {
        return Err(Error::Integrity);
    }
    for (i, (g, event, at)) in rows.into_iter().enumerate() {
        let decoded: ReferenceEvent = serde_json::from_str(&event)?;
        if event != r.events[i]
            || unsigned(g)? != decoded.generation
            || unsigned(at)? != r.plan.recorded_ms
            || &decoded.change != changes[i]
        {
            return Err(Error::Integrity);
        }
    }
    Ok(r)
}
pub(in crate::shared) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_catalog_reconcile")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if n > MAX_RECEIPTS {
        return Err(Error::Limit);
    }
    // Iterate one potentially large record at a time.
    let keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT scope,plan_sha256 FROM cas_catalog_reconcile ORDER BY scope,plan_sha256",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    for (s, p) in keys {
        let (first,last,hash,raw):(i64,i64,String,String)=sqlx::query_as("SELECT first_generation,last_generation,record_sha256,record_json FROM cas_catalog_reconcile WHERE scope=? AND plan_sha256=?")
            .bind(&s).bind(&p).fetch_one(&mut *conn).await.map_err(db)?;
        verify_record(conn, &s, &p, first, last, &hash, &raw).await?;
    }
    Ok(())
}
impl SharedCas {
    pub async fn preview_metadata_reconciliation(
        &mut self,
        dst: &mut SharedCas,
        scope: &Scope,
        source: &CatalogRevision,
        destination: &CatalogRevision,
        choices: &[MetadataChoice],
        at: u64,
    ) -> Result<MetadataPlan> {
        Ok(review(self, dst, scope, source, destination, choices, at)
            .await?
            .0)
    }
    /// All changes and the lineage receipt are one SQL transaction. No
    /// overwrite of destination pin/hold identity; rename or keep instead.
    pub async fn reconcile_metadata(
        &mut self,
        dst: &mut SharedCas,
        scope: &Scope,
        expected: &MetadataPlan,
        confirmed: bool,
    ) -> Result<MetadataReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let choices: Vec<_> = expected
            .decisions
            .iter()
            .map(|d| d.choice.clone())
            .collect();
        let (plan, lineage, events) = review(
            self,
            dst,
            scope,
            &expected.source,
            &expected.destination,
            &choices,
            expected.recorded_ms,
        )
        .await?;
        if &plan != expected {
            return Err(Error::Stale);
        }
        if events.is_empty() {
            return Err(Error::State);
        }
        let key = scope.key()?;
        let (receipts,n):(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM cas_catalog_reconcile),(SELECT count(*) FROM cas_catalog_event)")
            .fetch_one(&mut dst.conn).await.map_err(db)?;
        if receipts >= MAX_RECEIPTS
            || n.checked_add(number(events.len() as u64)?)
                .ok_or(Error::Limit)?
                > MAX_ROWS
        {
            return Err(Error::Limit);
        }
        let first = plan
            .destination
            .head
            .generation
            .checked_add(1)
            .ok_or(Error::Limit)?;
        let last = first
            .checked_add(events.len() as u64 - 1)
            .ok_or(Error::Limit)?;
        let raw = serde_json::to_string(&Record {
            plan: plan.clone(),
            lineage,
            events: events.clone(),
        })?;
        if raw.len() > MAX_ARCHIVE {
            return Err(Error::Limit);
        }
        let hash = digest(raw.as_bytes());
        let mut tx = dst.conn.begin().await.map_err(db)?;
        for event in events {
            let decoded: ReferenceEvent = serde_json::from_str(&event)?;
            sqlx::query("INSERT INTO cas_catalog_event VALUES(?,?,?,?,?,?)")
                .bind(&key)
                .bind(number(decoded.generation)?)
                .bind(decoded.previous_sha256.as_deref())
                .bind(digest(event.as_bytes()))
                .bind(number(plan.recorded_ms)?)
                .bind(event)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        sqlx::query("INSERT INTO cas_catalog_reconcile VALUES(?,?,?,?,?,?)")
            .bind(&key)
            .bind(&plan.plan_sha256)
            .bind(number(first)?)
            .bind(number(last)?)
            .bind(&hash)
            .bind(&raw)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        verify_record(
            &mut tx,
            &key,
            &plan.plan_sha256,
            number(first)?,
            number(last)?,
            &hash,
            &raw,
        )
        .await?;
        let view = load(&mut tx, &key).await?.ok_or(Error::Integrity)?.view();
        tx.commit().await.map_err(db)?;
        Ok(MetadataReceipt {
            plan_sha256: plan.plan_sha256,
            record_sha256: hash,
            source_lineage_sha256: plan.source_lineage_sha256,
            first_generation: first,
            last_generation: last,
            view,
            source_retained: true,
            runtime_leases_transferred: false,
        })
    }
    /// Read only the exact-scope audit. Reopen verifies its hash and event range.
    /// The view is current, not a reconstruction of the post-merge snapshot.
    pub async fn metadata_receipt(
        &mut self,
        scope: &Scope,
        plan_sha256: &str,
    ) -> Result<MetadataReceipt> {
        crate::require_id(plan_sha256)?;
        let key = scope.key()?;
        let (first,last,hash,raw):(i64,i64,String,String)=sqlx::query_as("SELECT first_generation,last_generation,record_sha256,record_json FROM cas_catalog_reconcile WHERE scope=? AND plan_sha256=?")
            .bind(&key).bind(plan_sha256).fetch_optional(&mut self.conn).await.map_err(db)?.ok_or(Error::Missing)?;
        let r = verify_record(&mut self.conn, &key, plan_sha256, first, last, &hash, &raw).await?;
        let view = self.shared_catalog(scope).await?;
        Ok(MetadataReceipt {
            plan_sha256: plan_sha256.into(),
            record_sha256: hash,
            source_lineage_sha256: r.plan.source_lineage_sha256,
            first_generation: unsigned(first)?,
            last_generation: unsigned(last)?,
            view,
            source_retained: true,
            runtime_leases_transferred: false,
        })
    }
}
