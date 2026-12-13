//! Owner-scoped recorded node and delegation metadata; never live capacity or dispatch.
use crate::cas_metadata::valid_id;
use crate::{
    DelegationPage, Instance, MemoryDomain, NodeDeviceKind, NodeKey, ResourceKind, Result,
    StoreError,
};
use ai_domain::{ConversationId, RunId, SessionId};
use std::time::{SystemTime, UNIX_EPOCH};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRow {
    pub key: NodeKey,
    pub paired_ms: u64,
    pub expires_ms: u64,
    pub revoked_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub domain: Option<String>,
    pub kind: NodeDeviceKind,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub revision: u64,
    pub observed_ms: u64,
    pub domains: Vec<MemoryDomain>,
    pub devices: Vec<Device>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub id: String,
    pub epoch: u64,
    pub inventory: u64,
    pub domain: String,
    pub kind: ResourceKind,
    pub bytes: u64,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeQuery {
    Catalog { after: Option<String> },
    Detail { key: NodeKey, after: Option<String> },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeView {
    Catalog {
        rows: Vec<NodeRow>,
        next: Option<String>,
        observed_ms: u64,
    },
    Detail {
        node: NodeRow,
        inventory: Option<Inventory>,
        reservations: Vec<Reservation>,
        next: Option<String>,
        observed_ms: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub session: SessionId,
    pub run: RunId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationQuery {
    Catalog {
        after: Option<RunId>,
    },
    Tasks {
        session: SessionId,
        run: RunId,
        after: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationView {
    Catalog {
        rows: Vec<RunRow>,
        next: Option<RunId>,
    },
    Tasks {
        session: SessionId,
        run: RunId,
        page: DelegationPage,
    },
}
fn now() -> Result<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StoreError::Integrity)?
            .as_millis(),
    )
    .map_err(|_| StoreError::IntegerRange)
}
fn u(v: i64) -> Result<u64> {
    u64::try_from(v).map_err(|_| StoreError::Integrity)
}
type RawNode = (String, i64, i64, i64, Option<i64>);
fn node((id, e, p, x, r): RawNode) -> Result<NodeRow> {
    if !valid_id(&id) || e <= 0 || x <= p || r.is_some_and(|r| r < p) {
        return Err(StoreError::Integrity);
    }
    Ok(NodeRow {
        key: NodeKey { id, epoch: u(e)? },
        paired_ms: u(p)?,
        expires_ms: u(x)?,
        revoked_ms: r.map(u).transpose()?,
    })
}
const N: &str = "SELECT n.node_id,n.epoch,n.paired_ms,n.expires_ms,n.revoked_ms FROM node_identity_epoch n JOIN local_owner l USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=?1 AND n.epoch=(SELECT max(p.epoch) FROM node_identity_epoch p WHERE p.owner_id=n.owner_id AND p.node_id=n.node_id)";
pub(super) async fn nodes(db: &Instance, uid: u32, query: NodeQuery) -> Result<NodeView> {
    let observed_ms = now()?;
    match query {
        NodeQuery::Catalog { after } => {
            if after.as_ref().is_some_and(|s| !valid_id(s)) {
                return Err(StoreError::InvalidCatalogPage);
            }
            let raw: Vec<RawNode> =
                sqlx::query_as(&format!("{N} AND n.node_id>?2 ORDER BY n.node_id LIMIT 16"))
                    .bind(i64::from(uid))
                    .bind(after.as_deref().unwrap_or(""))
                    .fetch_all(&db.pool)
                    .await?;
            let mut rows = raw.into_iter().map(node).collect::<Result<Vec<_>>>()?;
            let next = if rows.len() > 15 {
                rows.truncate(15);
                rows.last().map(|r| r.key.id.clone())
            } else {
                None
            };
            Ok(NodeView::Catalog {
                rows,
                next,
                observed_ms,
            })
        }
        NodeQuery::Detail { key, after } => {
            if !valid_id(&key.id) || key.epoch == 0 {
                return Err(StoreError::InvalidCatalogPage);
            }
            let raw: RawNode = sqlx::query_as(&format!("{N} AND n.node_id=?2 AND n.epoch=?3"))
                .bind(i64::from(uid))
                .bind(&key.id)
                .bind(i64::try_from(key.epoch).map_err(|_| StoreError::IntegerRange)?)
                .fetch_optional(&db.pool)
                .await?
                .ok_or(StoreError::SourceChanged)?;
            let node = node(raw)?;
            let inventory = if node.revoked_ms.is_none()
                && node.paired_ms <= observed_ms
                && node.expires_ms > observed_ms
            {
                db.current_node_inventory(uid, &key, observed_ms)
                    .await?
                    .map(|i| Inventory {
                        revision: i.revision,
                        observed_ms: i.observed_ms,
                        domains: i.inventory.domains,
                        devices: i
                            .inventory
                            .devices
                            .into_iter()
                            .map(|d| Device {
                                id: d.id,
                                domain: d.domain,
                                kind: d.kind,
                            })
                            .collect(),
                    })
            } else {
                None
            };
            let page = db
                .list_resource_reservations(uid, &key.id, after.as_deref(), 15)
                .await?;
            let reservations = page
                .records
                .into_iter()
                .map(|r| {
                    let v = r.reservation;
                    Reservation {
                        id: v.id,
                        epoch: v.node.epoch,
                        inventory: v.inventory,
                        domain: v.domain,
                        kind: v.kind,
                        bytes: v.bytes,
                        acquired_ms: v.acquired_ms,
                        expires_ms: v.expires_ms,
                        released_ms: r.released_ms,
                    }
                })
                .collect();
            Ok(NodeView::Detail {
                node,
                inventory,
                reservations,
                next: page.next,
                observed_ms,
            })
        }
    }
}
const D: &str = "SELECT b.session_id,b.run_id FROM delegation_budget b JOIN local_owner l USING(owner_id) JOIN conversation_session s ON s.owner_id=b.owner_id AND s.session_id=b.session_id JOIN run_session r ON r.owner_id=b.owner_id AND r.run_id=b.run_id AND r.session_id=b.session_id JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL";
pub(super) async fn delegation(
    db: &Instance,
    uid: u32,
    chat: &ConversationId,
    query: DelegationQuery,
) -> Result<DelegationView> {
    let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND c.conversation_id=? AND c.deleted_ms IS NULL)").bind(i64::from(uid)).bind(chat.as_str()).fetch_one(&db.pool).await?;
    if exists != 1 {
        return Err(StoreError::HistoryUnavailable);
    }
    match query {
        DelegationQuery::Catalog { after } => {
            let raw: Vec<(String, String)> =
                sqlx::query_as(&format!("{D} AND b.run_id>?3 ORDER BY b.run_id LIMIT 16"))
                    .bind(i64::from(uid))
                    .bind(chat.as_str())
                    .bind(after.as_ref().map_or("", RunId::as_str))
                    .fetch_all(&db.pool)
                    .await?;
            let mut rows = raw
                .into_iter()
                .map(|(s, r)| {
                    Ok(RunRow {
                        session: SessionId::parse(&s).map_err(|_| StoreError::Integrity)?,
                        run: RunId::parse(&r).map_err(|_| StoreError::Integrity)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let next = if rows.len() > 15 {
                rows.truncate(15);
                rows.last().map(|r| r.run.clone())
            } else {
                None
            };
            Ok(DelegationView::Catalog { rows, next })
        }
        DelegationQuery::Tasks {
            session,
            run,
            after,
        } => {
            let row: Option<(String, String)> =
                sqlx::query_as(&format!("{D} AND b.session_id=?3 AND b.run_id=?4"))
                    .bind(i64::from(uid))
                    .bind(chat.as_str())
                    .bind(session.as_str())
                    .bind(run.as_str())
                    .fetch_optional(&db.pool)
                    .await?;
            if row.is_none() {
                return Err(StoreError::HistoryUnavailable);
            }
            let page = db
                .list_delegated_tasks(uid, &session, &run, after, 15)
                .await?;
            Ok(DelegationView::Tasks { session, run, page })
        }
    }
}
