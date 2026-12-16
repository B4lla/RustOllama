#![cfg(all(target_os = "linux", feature = "credential-host"))]
use ai_domain::OwnerId;
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    credential_broker::{anchor, host, startup},
    credential_vault::{BackendError, OsStore},
};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
};

// Fixtures are test-only, never registered as production anchor/backend.
#[derive(Default)]
struct Anchor(Mutex<Vec<(anchor::Key, anchor::Stamp)>>);
impl anchor::Store for Anchor {
    fn read(&self, key: &anchor::Key) -> Result<Option<anchor::Stamp>, anchor::Error> {
        let rows = self.0.lock().map_err(|_| anchor::Error::Unavailable)?;
        Ok(rows.iter().find(|(k, _)| k == key).map(|(_, s)| *s))
    }
    fn compare_exchange(
        &self,
        key: &anchor::Key,
        expected: Option<anchor::Stamp>,
        next: anchor::Stamp,
    ) -> Result<(), anchor::Error> {
        let mut rows = self.0.lock().map_err(|_| anchor::Error::Unavailable)?;
        let pos = rows.iter().position(|(k, _)| k == key);
        if pos.map(|i| rows[i].1) != expected {
            return Err(anchor::Error::Conflict);
        }
        match pos {
            Some(i) if rows[i].1.revision.checked_add(1) == Some(next.revision) => {
                rows[i].1 = next;
            }
            None if next.revision == 0 => rows.push((key.clone(), next)),
            _ => return Err(anchor::Error::Conflict),
        }
        Ok(())
    }
}
struct NoSecrets;
impl OsStore for NoSecrets {
    fn read(&mut self, _: &str) -> Result<Vec<u8>, BackendError> {
        Err(BackendError::NotFound)
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
    fn delete(&mut self, _: &str) -> Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
}
struct Clock(u64);
impl host::Clock for Clock {
    fn now_ms(&self) -> Result<u64, host::Error> {
        Ok(self.0)
    }
}
fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
fn uid() -> u32 {
    let (a, _b) = tokio::net::UnixStream::pair().unwrap();
    a.peer_cred().unwrap().uid()
}

#[tokio::test]
async fn actual_f01_migration_and_lease_are_used_until_service_is_dropped() {
    let dir = private_dir();
    let db = Instance::initialize(dir.path()).await.unwrap();
    let owner = OwnerId::parse("credential-owner").unwrap();
    db.bind_local_owner(uid(), &owner).await.unwrap();
    let witness = Arc::new(Anchor::default());
    let (db, config) = db
        .attach_credential_host([42; 32], witness.clone())
        .await
        .unwrap();
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    let startup::Started::Suspended(service) = config
        .provision(&Clock(1), true, || Ok(NoSecrets))
        .await
        .unwrap()
    else {
        panic!("unexpected recovery");
    };
    assert!(!service.available());
    assert_eq!(service.revisions(), (0, 0));
    // The F01 guard, not just a separate broker lock, is still held.
    drop(db);
    let shared = service.shared();
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    drop(shared);
    let db = Instance::open(dir.path()).await.unwrap();
    let (db, config) = db.attach_credential_host([42; 32], witness).await.unwrap();
    let startup::Started::Suspended(service) =
        config.reopen(&Clock(2), || Ok(NoSecrets)).await.unwrap()
    else {
        panic!("unexpected recovery");
    };
    assert!(!service.available());
    assert_eq!(service.revisions(), (1, 0));
    drop(service);
    let db = Arc::try_unwrap(db).ok().unwrap();
    db.close().await;
    assert!(
        Instance::backup_preflight(dir.path())
            .await
            .unwrap()
            .fixture_blocked
    );
}

#[tokio::test]
async fn unbound_or_wrong_linux_principal_never_attaches() {
    for bind_wrong_uid in [false, true] {
        let dir = private_dir();
        let db = Instance::initialize(dir.path()).await.unwrap();
        if bind_wrong_uid {
            db.bind_local_owner(uid() ^ 1, &OwnerId::parse("wrong-owner").unwrap())
                .await
                .unwrap();
        }
        assert!(matches!(
            db.attach_credential_host([42; 32], Arc::new(Anchor::default()))
                .await,
            Err(StoreError::OwnerBinding)
        ));
        let db = Instance::open(dir.path()).await.unwrap();
        db.close().await;
    }
}

struct FailedClock;
impl host::Clock for FailedClock {
    fn now_ms(&self) -> Result<u64, host::Error> {
        Err(host::Error::Clock)
    }
}

#[tokio::test]
async fn shutdown_clock_failure_closes_live_admission_under_original_lease() {
    let dir = private_dir();
    let db = Instance::initialize(dir.path()).await.unwrap();
    db.bind_local_owner(uid(), &OwnerId::parse("credential-owner").unwrap())
        .await.unwrap();
    let (db, config) = db.attach_credential_host([42; 32], Arc::new(Anchor::default()))
        .await.unwrap();
    let startup::Started::Suspended(mut service) = config
        .provision(&Clock(1), true, || Ok(NoSecrets)).await.unwrap()
    else { panic!("unexpected recovery"); };
    service.set_available(2, true, true).await.unwrap();
    assert!(service.available());
    assert!(matches!(service.suspend_registered(&FailedClock).await, Err(host::Error::Clock)));
    assert!(!service.available());
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::Busy)));
    drop(service);
    Arc::try_unwrap(db).ok().unwrap().close().await;
}
