//! F01 host composition, never an IPC endpoint. This consumes the unique
//! leased Instance and retains it in the credential service, so there is no
//! second lock file, pool opening, or lease gap during recovery/shutdown.
//! Only Linux principal verification is currently implemented by F01.
use crate::{Instance, Result, StoreError, storage};
use ai_domain::OwnerId;
use ai_provider_gateway::credential_broker::{Hash, anchor, startup};
use std::sync::Arc;

impl Instance {
    async fn credential_owner(&self) -> Result<OwnerId> {
        storage::private_directory(&self.directory)?;
        let uid = storage::local_uid()?;
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?",
        )
        .bind(i64::from(uid))
        .fetch_optional(&self.pool)
        .await?;
        OwnerId::parse(&owner.ok_or(StoreError::OwnerBinding)?).map_err(|_| StoreError::Integrity)
    }

    /// Attach the broker to this exact schema/instance/owner. The host must
    /// supply an independently authenticated, rollback-protected anchor
    /// outside application backups and a stable installation identity.
    /// No account ID, UID, pool, lease path or owner is accepted from a
    /// caller. No implicit provisioning, backend probe or grant is issued.
    ///
    /// The returned Arc permits trusted read-only instance use while the
    /// broker is alive. It cannot be consumed for another attachment or
    /// explicitly closed until all service/recovery guards are dropped.
    pub async fn attach_credential_host(
        self,
        installation: Hash,
        witness: Arc<dyn anchor::Store>,
    ) -> Result<(Arc<Self>, startup::Configuration)> {
        let owner = self.credential_owner().await?;
        let instance = Arc::new(self);
        let config = startup::Configuration::new(
            instance.pool.clone(),
            owner,
            installation,
            witness,
            startup::Lease::retain_host_guard(instance.clone()),
        )
        .map_err(|_| StoreError::AuthorityTransition)?;
        Ok((instance, config))
    }

    /// Linux application-only backup boundary. The operator must independently
    /// verify both named persistent collections are non-synced and the
    /// installation identifier is stored outside application backups.
    /// No default collection and no fallback when the bus is unavailable.
    #[cfg(feature = "credential-linux")]
    pub async fn attach_linux_credential_host(
        self,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
    ) -> Result<(Arc<Self>, startup::Configuration)> {
        if !boundary_confirmed || witness_collection == vault_collection {
            return Err(StoreError::AuthorityTransition);
        }
        let owner = self.credential_owner().await?;
        verify_local_session_bus().await?;
        let instance = Arc::new(self);
        let config = startup::Configuration::linux_application_backup_anchor(
            instance.pool.clone(),
            owner,
            installation,
            startup::Lease::retain_host_guard(instance.clone()),
            witness_collection,
            boundary_confirmed,
        )
        .map_err(|_| StoreError::AuthorityTransition)?;
        Ok((instance, config))
    }
}

/// Accept only the standard local per-UID session socket, never tcp,
/// abstract sockets, arbitrary environment redirects, aliases or root/system
/// bus substitution. Same-UID programs remain trusted by this model.
#[cfg(feature = "credential-linux")]
async fn verify_local_session_bus() -> Result<()> {
    use std::{
        fs,
        os::unix::fs::{FileTypeExt, MetadataExt},
        path::PathBuf,
    };
    let uid = storage::local_uid()?;
    let directory = PathBuf::from(format!("/run/user/{uid}"));
    storage::private_directory(&directory)?;
    let socket = directory.join("bus");
    let expected = format!("unix:path=/run/user/{uid}/bus");
    if std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref() != Some(expected.as_str()) {
        return Err(StoreError::UnsafePath);
    }
    let before = fs::symlink_metadata(&socket)?;
    if !before.file_type().is_socket() || before.uid() != uid {
        return Err(StoreError::UnsafePath);
    }
    let stream = tokio::net::UnixStream::connect(&socket).await?;
    if stream.peer_cred()?.uid() != uid {
        return Err(StoreError::OwnerBinding);
    }
    let after = fs::symlink_metadata(&socket)?;
    if !after.file_type().is_socket()
        || after.uid() != uid
        || (before.dev(), before.ino()) != (after.dev(), after.ino())
    {
        return Err(StoreError::UnsafePath);
    }
    Ok(())
}
