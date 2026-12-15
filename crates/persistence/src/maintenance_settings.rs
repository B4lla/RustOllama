//! D17–D19, A4/A5: non-portable owner-wide maintenance settings.
//! Persistence and read-only retention projection, never service activation,
//! filesystem authorization, backup creation or data deletion.
use crate::{Instance, StoreError};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

pub const LOG_DAYS: u64 = 30;
pub const TELEMETRY_DAYS: u64 = 7;
pub const DAILY_BACKUPS: u8 = 7;
pub const WEEKLY_BACKUPS: u8 = 4;
pub const IDLE_SECONDS: u64 = 60;
const DAY_MS: u64 = 86_400_000;
const MAX_INVENTORY: usize = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Preferences {
    /// A5: disabled initially. Saving true does not install a service.
    pub autostart: bool,
    /// None means no user selection; do not invent a tray default.
    pub tray: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub manual_history_only: bool,
    pub encrypted_local_backups: bool,
    pub exclude_secrets: bool,
    pub daily_backups: u8,
    pub weekly_backups: u8,
    pub log_days: u64,
    pub telemetry_days: u64,
    pub idle_seconds: u64,
}
/// Approved A4/A5 baseline is not a portable import field.
pub const POLICY: Policy = Policy {
    manual_history_only: true, encrypted_local_backups: true, exclude_secrets: true,
    daily_backups: DAILY_BACKUPS, weekly_backups: WEEKLY_BACKUPS,
    log_days: LOG_DAYS, telemetry_days: TELEMETRY_DAYS, idle_seconds: IDLE_SECONDS,
};

#[derive(Debug)]
pub enum Error { Invalid, Unsupported, Denied, Stale, Unreviewed, Store(StoreError) }
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self { Self::Store(StoreError::Sql(e)) }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// Zero means no saved row; effective values then come from approved defaults.
    pub revision: u64,
    pub preferences: Preferences,
}
/// Legacy value is observational only once owner settings are available.
/// A missing owner row must be reviewed explicitly, never silently copied.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Status {
    pub owner:Snapshot,
    pub legacy_autostart_requested:bool,
}
impl Status{
    pub fn migration_pending(self)->bool{
        self.owner.revision==0&&self.legacy_autostart_requested
    }
}
pub struct Review {
    uid: u32,
    owner: String,
    prior: Snapshot,
    requested: Preferences,
    fingerprint: [u8; 32],
}
impl Review {
    pub fn previous(&self) -> Snapshot { self.prior }
    pub fn requested(&self) -> Preferences { self.requested }
    pub fn fingerprint(&self) -> [u8; 32] { self.fingerprint }
}
fn fingerprint(uid: u32, owner: &str, prior: Snapshot, requested: Preferences) -> [u8; 32] {
    fn encode(p: Preferences) -> [u8; 2] {
        [u8::from(p.autostart), match p.tray { None => 0, Some(false) => 1, Some(true) => 2 }]
    }
    let mut h = Sha256::new();
    h.update(b"f17-maintenance-settings-v1");
    h.update(uid.to_le_bytes());
    h.update((owner.len() as u64).to_le_bytes());
    h.update(owner.as_bytes());
    h.update(prior.revision.to_le_bytes());
    h.update(encode(prior.preferences));
    h.update(encode(requested));
    h.finalize().into()
}
async fn owner(tx: &mut Transaction<'_, Sqlite>, uid: u32) -> Result<String> {
    let owner: Option<String> = sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE linux_uid=?")
        .bind(i64::from(uid)).fetch_optional(&mut **tx).await?;
    let owner = owner.ok_or(Error::Denied)?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name='owner_maintenance_settings') OR (type='trigger' AND name IN ('owner_maintenance_settings_insert_guard','owner_maintenance_settings_update_guard','owner_maintenance_settings_delete_guard'))")
        .fetch_one(&mut **tx).await?;
    match n { 4 => Ok(owner), 0 => Err(Error::Unsupported), _ => Err(Error::Invalid) }
}
async fn read(tx: &mut Transaction<'_, Sqlite>, owner: &str) -> Result<Snapshot> {
    let row: Option<(i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT revision,autostart,tray FROM owner_maintenance_settings WHERE owner_id=?")
        .bind(owner).fetch_optional(&mut **tx).await?;
    match row {
        None => Ok(Snapshot { revision: 0, preferences: Preferences::default() }),
        Some((r, a, t)) if r > 0 && matches!(a, 0 | 1) && matches!(t, None | Some(0 | 1)) =>
            Ok(Snapshot { revision: r as u64, preferences: Preferences { autostart: a == 1, tray: t.map(|v| v == 1) } }),
        _ => Err(Error::Invalid),
    }
}
impl Instance {
    pub async fn maintenance_settings_status(&self,uid:u32)->Result<Status>{
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid).await?;
        let snapshot=read(&mut tx,&owner).await?;
        let rows:Vec<(i64,i64)>=sqlx::query_as("SELECT singleton,autostart_requested FROM product_preference LIMIT 2")
            .fetch_all(&mut *tx).await?;
        let legacy_autostart_requested=match rows.as_slice(){
            [(1,0)]=>false,[(1,1)]=>true,_=>return Err(Error::Invalid),
        };
        tx.commit().await?;
        Ok(Status{owner:snapshot,legacy_autostart_requested})
    }
    pub async fn maintenance_settings(&self, uid: u32) -> Result<Snapshot> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid).await?;
        let snapshot = read(&mut tx, &owner).await?;
        tx.commit().await?;
        Ok(snapshot)
    }
    /// Global only: never inherited by workspace or imported from a file.
    pub async fn preview_maintenance_settings(&self, uid: u32, expected: u64, requested: Preferences) -> Result<Review> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid).await?;
        let prior = read(&mut tx, &owner).await?;
        if expected != prior.revision { return Err(Error::Stale); }
        let fingerprint = fingerprint(uid, &owner, prior, requested);
        tx.commit().await?;
        Ok(Review { uid, owner, prior, requested, fingerprint })
    }
    /// The caller must enforce trusted host authorization. A digest is not
    /// identity, and saving metadata must not change OS services or timers.
    /// Even a no-op consumes the revision to prevent replay.
    pub async fn apply_maintenance_settings(&mut self, uid: u32, review: Review,
        confirmed: [u8; 32], authorized: bool) -> Result<Snapshot> {
        if !authorized || uid != review.uid { return Err(Error::Denied); }
        if confirmed != review.fingerprint { return Err(Error::Unreviewed); }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid).await?;
        if owner != review.owner { return Err(Error::Denied); }
        let prior = read(&mut tx, &owner).await?;
        if prior != review.prior || fingerprint(uid, &owner, prior, review.requested) != confirmed {
            return Err(Error::Stale);
        }
        let revision = prior.revision.checked_add(1).filter(|r| *r <= i64::MAX as u64).ok_or(Error::Invalid)?;
        let a = i64::from(review.requested.autostart);
        let t = review.requested.tray.map(i64::from);
        let n = if prior.revision == 0 {
            sqlx::query("INSERT INTO owner_maintenance_settings(owner_id,revision,autostart,tray) VALUES(?,1,?,?)")
                .bind(&owner).bind(a).bind(t).execute(&mut *tx).await?.rows_affected()
        } else {
            sqlx::query("UPDATE owner_maintenance_settings SET revision=?,autostart=?,tray=? WHERE owner_id=? AND revision=?")
                .bind(revision as i64).bind(a).bind(t).bind(&owner).bind(prior.revision as i64)
                .execute(&mut *tx).await?.rows_affected()
        };
        if n != 1 { return Err(Error::Stale); }
        let current=read(&mut tx,&owner).await?;
        if current!=(Snapshot{revision,preferences:review.requested}){return Err(Error::Stale);}
        tx.commit().await?;
        Ok(current)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category { Conversation, Decision, OperationalLog, DetailedTelemetry, Backup, Tombstone, Other }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Opaque host-supplied identity, never a path or SQL selector.
    pub id: [u8; 32],
    pub category: Category,
    pub last_write_utc_ms: u64,
    pub bytes: u64,
    pub pinned: bool,
    pub active: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition { ManualOnly, SeparatePolicy, Incomplete, Referenced, WithinRetention, Candidate }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry { pub id: [u8; 32], pub disposition: Disposition }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPreview { pub entries: Vec<Entry>, pub candidate_bytes: u64, pub fingerprint: [u8; 32] }
/// Read-only classification of host-provided inventory. No path, owner
/// authentication, lease coverage, clock freshness or deletion is established.
/// Backups and tombstones are deliberately outside the age-based policy.
pub fn retention_preview(owner: [u8; 32], revision: u64, now_utc_ms: u64,
    complete: bool, items: &[Item]) -> Result<RetentionPreview> {
    if owner == [0; 32] || revision == 0 || now_utc_ms == 0 || items.len() > MAX_INVENTORY {
        return Err(Error::Invalid);
    }
    let mut sorted: Vec<&Item> = items.iter().collect();
    sorted.sort_unstable_by_key(|i| i.id);
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(items.len());
    let mut candidate_bytes = 0u64;
    let mut h = Sha256::new();
    h.update(b"f17-retention-preview-v1");
    h.update(owner); h.update(revision.to_le_bytes()); h.update(now_utc_ms.to_le_bytes());
    h.update([u8::from(complete)]);
    h.update((items.len() as u64).to_le_bytes());
    for i in sorted {
        if i.id == [0; 32] || !seen.insert(i.id) || i.last_write_utc_ms == 0 || i.last_write_utc_ms > now_utc_ms {
            return Err(Error::Invalid);
        }
        let age = now_utc_ms - i.last_write_utc_ms;
        let disposition = match i.category {
            Category::Conversation | Category::Decision => Disposition::ManualOnly,
            Category::Backup | Category::Tombstone | Category::Other => Disposition::SeparatePolicy,
            Category::OperationalLog | Category::DetailedTelemetry => {
                let days = if i.category == Category::OperationalLog { LOG_DAYS } else { TELEMETRY_DAYS };
                if !complete { Disposition::Incomplete }
                else if i.pinned || i.active { Disposition::Referenced }
                else if age < days * DAY_MS { Disposition::WithinRetention }
                else { Disposition::Candidate }
            }
        };
        if disposition == Disposition::Candidate {
            candidate_bytes = candidate_bytes.checked_add(i.bytes).ok_or(Error::Invalid)?;
        }
        h.update(i.id); h.update([i.category as u8, u8::from(i.pinned), u8::from(i.active)]);
        h.update(i.last_write_utc_ms.to_le_bytes()); h.update(i.bytes.to_le_bytes());
        entries.push(Entry { id: i.id, disposition });
    }
    Ok(RetentionPreview { entries, candidate_bytes, fingerprint: h.finalize().into() })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use ai_domain::OwnerId;
    fn dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap(); }
        d
    }
    async fn fixture(d: &tempfile::TempDir) -> Instance {
        let mut db = Instance::initialize(d.path()).await.unwrap();
        db.bind_local_owner(42, &OwnerId::parse("alice").unwrap()).await.unwrap();
        sqlx::raw_sql(include_str!("../../../docs/evidence/f17-maintenance-settings/schema.sql"))
            .execute(&db.pool).await.unwrap();
        db
    }
    #[tokio::test]
    async fn schema_gate_and_portable_import_excludes_service_preferences() {
        let d = dir();
        let mut db = Instance::initialize(d.path()).await.unwrap();
        db.bind_local_owner(42, &OwnerId::parse("alice").unwrap()).await.unwrap();
        assert!(matches!(db.maintenance_settings(42).await, Err(Error::Unsupported)));
        assert!(crate::portable_settings::Profile::parse(br#"{"version":2,"settings":{"autostart":true}}"#).is_err());
    }
    #[tokio::test]
    async fn revision_replay_and_confirmation() {
        let d = dir(); let mut db = fixture(&d).await;
        assert_eq!(db.maintenance_settings(42).await.unwrap().revision, 0);
        let p = Preferences { autostart: true, tray: Some(false) };
        let a = db.preview_maintenance_settings(42, 0, p).await.unwrap();
        let b = db.preview_maintenance_settings(42, 0, p).await.unwrap();
        let h = a.fingerprint();
        assert_eq!(db.apply_maintenance_settings(42, a, h, true).await.unwrap().revision, 1);
        assert!(matches!(db.apply_maintenance_settings(42, b, h, true).await, Err(Error::Stale)));
        let c = db.preview_maintenance_settings(42, 1, p).await.unwrap();
        assert!(matches!(db.apply_maintenance_settings(42, c, [0; 32], true).await, Err(Error::Unreviewed)));
        let c = db.preview_maintenance_settings(42, 1, p).await.unwrap();
        let h = c.fingerprint();
        assert!(matches!(db.apply_maintenance_settings(42, c, h, false).await, Err(Error::Denied)));
        assert!(matches!(db.maintenance_settings(43).await, Err(Error::Denied)));
        assert_eq!(db.maintenance_settings(42).await.unwrap().preferences, p);
    }
    #[tokio::test]
    async fn legacy_writer_fenced_and_explicit_owner_choice_preserved(){
        let d=dir();
        let mut db=Instance::initialize(d.path()).await.unwrap();
        db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        db.set_autostart_preference(true).await.unwrap();
        sqlx::raw_sql(include_str!("../../../docs/evidence/f17-maintenance-settings/schema.sql"))
            .execute(&db.pool).await.unwrap();
        let before=db.maintenance_settings_status(42).await.unwrap();
        assert!(before.migration_pending());
        assert!(db.owner_maintenance_schema_present().await.unwrap());
        assert!(db.product_preferences().await.is_err());
        assert!(db.set_autostart_preference(false).await.is_err());
        let p=Preferences{autostart:false,tray:Some(true)};
        let review=db.preview_maintenance_settings(42,0,p).await.unwrap();
        let h=review.fingerprint();
        db.apply_maintenance_settings(42,review,h,true).await.unwrap();
        let after=db.maintenance_settings_status(42).await.unwrap();
        assert_eq!(after.owner.preferences,p);
        assert!(after.legacy_autostart_requested);
        assert!(!after.migration_pending());
        assert!(db.set_autostart_preference(true).await.is_err());
    }
    #[tokio::test]
    async fn sql_rejects_rewind_delete_and_noncanonical_values() {
        let d = dir(); let mut db = fixture(&d).await;
        let review = db.preview_maintenance_settings(42, 0, Preferences::default()).await.unwrap();
        let h = review.fingerprint();
        db.apply_maintenance_settings(42, review, h, true).await.unwrap();
        for sql in ["UPDATE owner_maintenance_settings SET revision=1",
            "UPDATE owner_maintenance_settings SET revision=2,autostart=2",
            "DELETE FROM owner_maintenance_settings"] {
            assert!(sqlx::query(sql).execute(&db.pool).await.is_err());
        }
    }
    fn item(n: u8, category: Category, days: u64) -> Item {
        Item { id: [n; 32], category, last_write_utc_ms: 100 * DAY_MS - days * DAY_MS,
            bytes: 10, pinned: false, active: false }
    }
    #[test]
    fn only_expired_unreferenced_operational_categories_are_candidates() {
        let mut pinned = item(5, Category::DetailedTelemetry, 8); pinned.pinned = true;
        let items = [item(1, Category::Conversation, 90), item(2, Category::OperationalLog, 30),
            item(3, Category::DetailedTelemetry, 6), item(4, Category::Tombstone, 90), pinned,
            item(6, Category::Decision, 90), item(7, Category::Backup, 90)];
        let p = retention_preview([1; 32], 1, 100 * DAY_MS, true, &items).unwrap();
        assert_eq!(p.candidate_bytes, 10);
        assert_eq!(p.entries.iter().map(|e| e.disposition).collect::<Vec<_>>(),
            vec![Disposition::ManualOnly, Disposition::Candidate, Disposition::WithinRetention,
            Disposition::SeparatePolicy, Disposition::Referenced, Disposition::ManualOnly, Disposition::SeparatePolicy]);
        let p = retention_preview([1; 32], 1, 100 * DAY_MS, false, &items).unwrap();
        assert_eq!(p.candidate_bytes, 0);
    }
    #[test]
    fn rejects_duplicates_future_and_overflow_and_binds_revision() {
        let a = item(1, Category::OperationalLog, 30);
        assert!(retention_preview([1; 32], 1, 100 * DAY_MS, true, &[a.clone(), a.clone()]).is_err());
        assert!(retention_preview([1; 32], 1, 1, true, &[a.clone()]).is_err());
        let x = retention_preview([1; 32], 1, 100 * DAY_MS, true, &[a.clone()]).unwrap();
        let y = retention_preview([1; 32], 2, 100 * DAY_MS, true, &[a.clone()]).unwrap();
        assert_ne!(x.fingerprint, y.fingerprint);
        let mut huge = a; huge.bytes = u64::MAX;
        assert!(retention_preview([1; 32], 1, 100 * DAY_MS, true,
            &[huge, item(2, Category::DetailedTelemetry, 7)]).is_err());
    }
}
