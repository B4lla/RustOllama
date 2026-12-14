//! Offline node identity/inventory declarations; no authenticated pairing,
//! capacity measurement, remote admission or resource control.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeKey {
    pub id: String,
    pub epoch: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryDomainKind {
    System,
    Dedicated,
    Shared,
    Unknown,
}
impl MemoryDomainKind {
    fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dedicated => "dedicated",
            Self::Shared => "shared",
            Self::Unknown => "unknown",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "system" => Ok(Self::System),
            "dedicated" => Ok(Self::Dedicated),
            "shared" => Ok(Self::Shared),
            "unknown" => Ok(Self::Unknown),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityObservation {
    Measured,
    Estimated,
    Unknown,
}
impl CapacityObservation {
    fn name(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Estimated => "estimated",
            Self::Unknown => "unknown",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "measured" => Ok(Self::Measured),
            "estimated" => Ok(Self::Estimated),
            "unknown" => Ok(Self::Unknown),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDomain {
    pub id: String,
    pub kind: MemoryDomainKind,
    pub installed: Option<u64>,
    pub available: Option<u64>,
    pub reservable: Option<u64>,
    pub observation: CapacityObservation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeDeviceKind {
    Cpu,
    Gpu,
    Npu,
    Other,
}
impl NodeDeviceKind {
    fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Npu => "npu",
            Self::Other => "other",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "cpu" => Ok(Self::Cpu),
            "gpu" => Ok(Self::Gpu),
            "npu" => Ok(Self::Npu),
            "other" => Ok(Self::Other),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDevice {
    pub id: String,
    pub domain: Option<String>,
    pub kind: NodeDeviceKind,
    pub capability_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryDraft {
    pub boot_id: String,
    pub hash: [u8; 32],
    pub domains: Vec<MemoryDomain>,
    pub devices: Vec<NodeDevice>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryRecord {
    pub revision: u64,
    pub observed_ms: u64,
    pub inventory: InventoryDraft,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Inference,
    Agent,
    Test,
    Transfer,
}
impl ResourceKind {
    fn name(self) -> &'static str {
        match self {
            Self::Inference => "inference",
            Self::Agent => "agent",
            Self::Test => "test",
            Self::Transfer => "transfer",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "inference" => Ok(Self::Inference),
            "agent" => Ok(Self::Agent),
            "test" => Ok(Self::Test),
            "transfer" => Ok(Self::Transfer),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceReservation {
    pub id: String,
    pub node: NodeKey,
    pub inventory: u64,
    pub domain: String,
    pub work_ref: String,
    pub kind: ResourceKind,
    pub bytes: u64,
    pub acquired_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRecord {
    pub reservation: ResourceReservation,
    pub released_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePage {
    pub records: Vec<ResourceRecord>,
    pub next: Option<String>,
}
fn key_ok(k: &NodeKey) -> bool {
    valid_id(&k.id) && k.epoch > 0
}
fn domain_ok(d: &MemoryDomain) -> bool {
    valid_id(&d.id)
        && !d.installed.zip(d.available).is_some_and(|(i, a)| a > i)
        && !d.reservable.is_some_and(|r| {
            d.observation != CapacityObservation::Measured || d.available.map_or(true, |a| r > a)
        })
        && !(d.observation == CapacityObservation::Unknown
            && (d.available.is_some() || d.reservable.is_some()))
}
fn next(current: i64, expected: u64) -> Result<i64> {
    if current != int(expected)? {
        return Err(StoreError::NodeTransition);
    }
    current.checked_add(1).ok_or(StoreError::IntegerRange)
}
fn reservation_ok(d: &ResourceReservation) -> bool {
    key_ok(&d.node)
        && valid_id(&d.id)
        && valid_id(&d.domain)
        && valid_id(&d.work_ref)
        && d.inventory > 0
        && d.bytes > 0
        && d.expires_ms > d.acquired_ms
}
impl Instance {
    /// Record reviewed identity metadata, not actual TLS pairing.
    pub async fn record_node_epoch(
        &mut self,
        uid: u32,
        id: &str,
        expected: u64,
        spki: [u8; 32],
        review: &str,
        now: u64,
        expires: u64,
    ) -> Result<NodeKey> {
        if !valid_id(id) || !valid_id(review) || !valid_hash(&spki) || expires <= now {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(epoch),0) FROM node_identity_epoch WHERE owner_id=? AND node_id=?",
        )
        .bind(&owner)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let epoch = next(current, expected)?;
        sqlx::query("INSERT INTO node_identity_epoch(owner_id,node_id,epoch,spki_hash,review_ref,paired_ms,expires_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(id).bind(epoch).bind(spki.as_slice()).bind(review).bind(int(now)?).bind(int(expires)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(NodeKey {
            id: id.into(),
            epoch: uint(epoch)?,
        })
    }
    pub async fn revoke_node_epoch(&mut self, uid: u32, k: &NodeKey, now: u64) -> Result<()> {
        if !key_ok(k) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let n=sqlx::query("UPDATE node_identity_epoch SET revoked_ms=? WHERE owner_id=? AND node_id=? AND epoch=? AND revoked_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(&k.id).bind(int(k.epoch)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::NodeTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Inventory + domains + devices + seal in one transaction. Shared domains
    /// are counted once by identity, not once per device. No actual probing.
    pub async fn append_node_inventory(
        &mut self,
        uid: u32,
        k: &NodeKey,
        expected: u64,
        d: &InventoryDraft,
        now: u64,
    ) -> Result<u64> {
        if !key_ok(k)
            || !valid_id(&d.boot_id)
            || !valid_hash(&d.hash)
            || d.domains.len() > 128
            || d.devices.len() > 128
            || d.domains.iter().any(|d| !domain_ok(d))
            || d.devices.iter().any(|v| {
                !valid_id(&v.id)
                    || !valid_hash(&v.capability_hash)
                    || v.domain
                        .as_ref()
                        .is_some_and(|id| !d.domains.iter().any(|m| &m.id == id))
            })
            || d.domains
                .iter()
                .map(|d| &d.id)
                .collect::<BTreeSet<_>>()
                .len()
                != d.domains.len()
            || d.devices
                .iter()
                .map(|d| &d.id)
                .collect::<BTreeSet<_>>()
                .len()
                != d.devices.len()
        {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let epoch = int(k.epoch)?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM node_inventory_revision WHERE owner_id=? AND node_id=? AND epoch=?").bind(&owner).bind(&k.id).bind(epoch).fetch_one(&mut *tx).await?;
        let rev = next(current, expected)?;
        let at = int(now)?;
        sqlx::query("INSERT INTO node_inventory_revision VALUES(?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&k.id)
            .bind(epoch)
            .bind(rev)
            .bind(&d.boot_id)
            .bind(d.hash.as_slice())
            .bind(at)
            .execute(&mut *tx)
            .await?;
        for m in &d.domains {
            sqlx::query("INSERT INTO node_memory_domain VALUES(?,?,?,?,?,?,?,?,?,?)")
                .bind(&owner)
                .bind(&k.id)
                .bind(epoch)
                .bind(rev)
                .bind(&m.id)
                .bind(m.kind.name())
                .bind(m.installed.map(int).transpose()?)
                .bind(m.available.map(int).transpose()?)
                .bind(m.reservable.map(int).transpose()?)
                .bind(m.observation.name())
                .execute(&mut *tx)
                .await?;
        }
        for v in &d.devices {
            sqlx::query("INSERT INTO node_device VALUES(?,?,?,?,?,?,?,?)")
                .bind(&owner)
                .bind(&k.id)
                .bind(epoch)
                .bind(rev)
                .bind(&v.id)
                .bind(v.domain.as_deref())
                .bind(v.kind.name())
                .bind(v.capability_hash.as_slice())
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO node_inventory_seal VALUES(?,?,?,?,?)")
            .bind(&owner)
            .bind(&k.id)
            .bind(epoch)
            .bind(rev)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(rev)
    }
    /// Latest sealed inventory of a live epoch, never a fallback or freshness
    /// guarantee beyond the recorded epoch lifetime.
    pub async fn current_node_inventory(
        &self,
        uid: u32,
        k: &NodeKey,
        now: u64,
    ) -> Result<Option<InventoryRecord>> {
        if !key_ok(k) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let epoch = int(k.epoch)?;
        let row:Option<(i64,String,Vec<u8>,i64)>=sqlx::query_as("SELECT i.revision_no,i.boot_id,i.inventory_hash,i.observed_ms FROM node_inventory_revision i JOIN node_inventory_seal s USING(owner_id,node_id,epoch,revision_no) JOIN node_identity_epoch n USING(owner_id,node_id,epoch) WHERE i.owner_id=?1 AND i.node_id=?2 AND i.epoch=?3 AND n.revoked_ms IS NULL AND s.sealed_ms<=?4 AND n.expires_ms>?4 AND i.revision_no=(SELECT max(p.revision_no) FROM node_inventory_revision p WHERE p.owner_id=i.owner_id AND p.node_id=i.node_id AND p.epoch=i.epoch)")
            .bind(&owner).bind(&k.id).bind(epoch).bind(int(now)?).fetch_optional(&mut *tx).await?;
        let Some((rev, boot, hash, observed)) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let domains:Vec<(String,String,Option<i64>,Option<i64>,Option<i64>,String)>=sqlx::query_as("SELECT domain_id,kind,installed_bytes,available_bytes,reservable_bytes,observation FROM node_memory_domain WHERE owner_id=? AND node_id=? AND epoch=? AND revision_no=? ORDER BY domain_id LIMIT 129")
            .bind(&owner).bind(&k.id).bind(epoch).bind(rev).fetch_all(&mut *tx).await?;
        let devices:Vec<(String,Option<String>,String,Vec<u8>)>=sqlx::query_as("SELECT device_id,domain_id,kind,capability_hash FROM node_device WHERE owner_id=? AND node_id=? AND epoch=? AND revision_no=? ORDER BY device_id LIMIT 129")
            .bind(&owner).bind(&k.id).bind(epoch).bind(rev).fetch_all(&mut *tx).await?;
        if domains.len() > 128 || devices.len() > 128 || !valid_id(&boot) {
            return Err(StoreError::Integrity);
        }
        let mut ds = Vec::new();
        let mut vs = Vec::new();
        for (id, kind, i, a, r, o) in domains {
            let d = MemoryDomain {
                id,
                kind: MemoryDomainKind::parse(&kind)?,
                installed: i.map(uint).transpose()?,
                available: a.map(uint).transpose()?,
                reservable: r.map(uint).transpose()?,
                observation: CapacityObservation::parse(&o)?,
            };
            if !domain_ok(&d) {
                return Err(StoreError::Integrity);
            }
            ds.push(d);
        }
        for (id, domain, kind, h) in devices {
            if !valid_id(&id)
                || domain
                    .as_ref()
                    .is_some_and(|id| !ds.iter().any(|m| &m.id == id))
            {
                return Err(StoreError::Integrity);
            }
            vs.push(NodeDevice {
                id,
                domain,
                kind: NodeDeviceKind::parse(&kind)?,
                capability_hash: decode_hash(h)?,
            });
        }
        tx.commit().await?;
        Ok(Some(InventoryRecord {
            revision: uint(rev)?,
            observed_ms: uint(observed)?,
            inventory: InventoryDraft {
                boot_id: boot,
                hash: decode_hash(hash)?,
                domains: ds,
                devices: vs,
            },
        }))
    }
    /// Logical bookkeeping reservation only. DDL checks exact latest sealed
    /// measured domain, sum of unreleased bytes, epoch and inventory fencing.
    /// No worker can be launched based on this record alone.
    pub async fn record_resource_reservation(
        &mut self,
        uid: u32,
        d: &ResourceReservation,
    ) -> Result<()> {
        if !reservation_ok(d) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        sqlx::query("INSERT INTO resource_lease(owner_id,lease_id,node_id,epoch,inventory_no,domain_id,work_ref,kind,bytes,acquired_ms,expires_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.id).bind(&d.node.id).bind(int(d.node.epoch)?).bind(int(d.inventory)?).bind(&d.domain).bind(&d.work_ref).bind(d.kind.name()).bind(int(d.bytes)?).bind(int(d.acquired_ms)?).bind(int(d.expires_ms)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Explicit release of an exact reservation, including old/revoked epochs.
    /// Caller must independently verify cessation; hash is only a declaration.
    pub async fn record_resource_release(
        &mut self,
        uid: u32,
        d: &ResourceReservation,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !reservation_ok(d) || !valid_hash(&evidence) || now < d.acquired_ms {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let n=sqlx::query("UPDATE resource_lease SET released_ms=?,release_evidence=? WHERE owner_id=? AND lease_id=? AND node_id=? AND epoch=? AND inventory_no=? AND domain_id=? AND work_ref=? AND kind=? AND bytes=? AND acquired_ms=? AND expires_ms=? AND released_ms IS NULL")
            .bind(int(now)?).bind(evidence.as_slice()).bind(&owner).bind(&d.id).bind(&d.node.id).bind(int(d.node.epoch)?).bind(int(d.inventory)?).bind(&d.domain).bind(&d.work_ref).bind(d.kind.name()).bind(int(d.bytes)?).bind(int(d.acquired_ms)?).bind(int(d.expires_ms)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::NodeTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Includes expired, revoked and historical reservations; expiry is not release.
    pub async fn list_resource_reservations(
        &self,
        uid: u32,
        node: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ResourcePage> {
        if !valid_id(node) || !(1..=64).contains(&limit) || after.is_some_and(|id| !valid_id(id)) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let rows:Vec<(String,i64,i64,String,String,String,i64,i64,i64,Option<i64>)>=sqlx::query_as("SELECT lease_id,epoch,inventory_no,domain_id,work_ref,kind,bytes,acquired_ms,expires_ms,released_ms FROM resource_lease WHERE owner_id=? AND node_id=? AND lease_id>? ORDER BY lease_id LIMIT ?")
            .bind(&owner).bind(node).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, e, i, domain, work, kind, b, a, x, r) in rows {
            let d = ResourceReservation {
                id,
                node: NodeKey {
                    id: node.into(),
                    epoch: uint(e)?,
                },
                inventory: uint(i)?,
                domain,
                work_ref: work,
                kind: ResourceKind::parse(&kind)?,
                bytes: uint(b)?,
                acquired_ms: uint(a)?,
                expires_ms: uint(x)?,
            };
            if !reservation_ok(&d) || r.is_some_and(|r| r < a) {
                return Err(StoreError::Integrity);
            }
            records.push(ResourceRecord {
                reservation: d,
                released_ms: r.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(
                records
                    .last()
                    .ok_or(StoreError::Integrity)?
                    .reservation
                    .id
                    .clone(),
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(ResourcePage { records, next })
    }
}
