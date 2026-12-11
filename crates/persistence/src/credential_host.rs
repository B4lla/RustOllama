//! F01 host composition, never an IPC endpoint. This consumes the unique
//! leased Instance and retains it in the credential service, so there is no
//! second lock file, pool opening, or lease gap during recovery/shutdown.
//! Only Linux principal verification is currently implemented by F01.
use crate::{Instance, Result, StoreError, storage};
use ai_domain::OwnerId;
use ai_provider_gateway::credential_broker::{Hash, anchor, startup};
use std::sync::Arc;

impl Instance {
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
        storage::private_directory(&self.directory)?;
        let uid = storage::local_uid()?;
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?",
        )
        .bind(i64::from(uid))
        .fetch_optional(&self.pool)
        .await?;
        let owner = OwnerId::parse(&owner.ok_or(StoreError::OwnerBinding)?)
            .map_err(|_| StoreError::Integrity)?;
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
}
