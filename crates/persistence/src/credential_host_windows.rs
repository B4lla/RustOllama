//! Windows composition of the existing F01 instance lease and F18
//! application-backup anchor. No numeric UID is fabricated from a SID.
//! The SID binding is checked when present; no UID-bound store adoption.
use crate::{Instance, Result, StoreError};
use ai_provider_gateway::{
    claude::manual::native::catalog::windows::{principal::Principal,verify_product_store},
    credential_broker::{Hash,startup},
};
use std::sync::Arc;

impl Instance {
    /// Windows broker startup before platform-neutral canonical registration
    /// is available. Only a genuinely UID-unbound product database can be
    /// used. The existing F18 durable journals/OS anchors retain the SID
    /// owner, and no canonical account/session write is enabled by this.
    /// Caller supplies a trusted stable installation identity outside app
    /// backups and independently confirms the Credential Manager boundary.
    pub async fn attach_windows_credential_host(
        self, installation:Hash, boundary_confirmed:bool,
    )->Result<(Arc<Self>,startup::Configuration)>{
        if !boundary_confirmed || installation==[0;32]{return Err(StoreError::AuthorityTransition);}
        let principal=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&principal,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let owner=principal.owner().clone();
        let incompatible:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_owner) OR EXISTS(SELECT 1 FROM credential_authority WHERE owner_id<>?) OR EXISTS(SELECT 1 FROM credential_registry WHERE owner_id<>?) OR EXISTS(SELECT 1 FROM local_windows_owner WHERE owner_id<>?)"
        ).bind(owner.as_str()).bind(owner.as_str()).bind(owner.as_str()).fetch_one(&self.pool).await?;
        if incompatible!=0{return Err(StoreError::OwnerBinding);}
        verify_product_store(&principal,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let instance=Arc::new(self);
        let config=startup::Configuration::windows_application_backup_anchor(
            instance.pool.clone(),owner,installation,
            startup::Lease::retain_host_guard(instance.clone()),boundary_confirmed,
        ).map_err(|_|StoreError::AuthorityTransition)?;
        verify_product_store(&principal,instance.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok((instance,config))
    }
}
