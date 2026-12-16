//! Native identity and private-profile observation from #24. This stage
//! deliberately exposes no launcher, recovery, provisioning or credentials.
use super::{Error, OwnerId};
#[cfg(feature = "claude-windows-acl-lab")]
use super::canonical;
pub mod principal;
#[cfg(feature = "claude-windows-acl-lab")]
pub mod acl;

/// Read the exact current OS user's existing profile catalogue under its
/// original journal lease. No caller-supplied owner or implicit store creation.
/// Paths availability is private-directory readiness, not login/entitlement.
#[cfg(feature = "claude-windows-acl-lab")]
pub fn inspect_private_profiles(root: &std::path::Path) -> Result<Vec<super::ProfileStatus>, Error> {
    let principal = principal::Principal::current()?;
    let root = canonical(root, false)?;
    acl::check_native_store(&principal, &root)?;
    let journal = super::Journal::open_existing(&root).map_err(|e| match e {
        super::journal::Error::Busy => Error::Busy,
        _ => Error::Uncertain,
    })?;
    acl::check_native_store(&principal, &root)?;
    let mut catalog = super::Catalog::open(journal, principal.owner().clone())?;
    catalog.profiles.require_windows_private(principal.owner().clone());
    let mut rows = catalog.status()?;
    for row in &mut rows {
        row.paths_available = catalog.profiles.select(&row.account).is_ok();
    }
    principal.recheck()?;
    acl::check_native_store(&principal, &root)?;
    catalog.ready()?;
    Ok(rows)
}

#[cfg(feature = "claude-windows-maintenance-lab")]
pub mod maintenance;

/// Review a retained native fixed record without opening an idle catalogue.
/// The result is a correlation token, not authority to clear the fence.
#[cfg(feature = "claude-windows-acl-lab")]
pub fn review_fixed_recovery(root: &std::path::Path) -> Result<super::ExternalReview, Error> {
    let principal = principal::Principal::current()?;
    let root = canonical(root, false)?;
    acl::check_native_store(&principal, &root)?;
    let journal = super::Journal::open_existing(&root).map_err(|e| match e {
        super::journal::Error::Busy => Error::Busy,
        _ => Error::Uncertain,
    })?;
    if super::checked_file(&root, &root.join(super::EXTERNAL))? ||
        super::fixed_fence::pending_bytes(&root)?.is_none() {
        return Err(Error::Uncertain);
    }
    let review = super::external_review(&journal, principal.owner())?;
    acl::check_native_store(&principal, &root)?;
    principal.recheck()?;
    if super::external_review(&journal, principal.owner())? != review {
        return Err(Error::Uncertain);
    }
    Ok(review)
}

#[cfg(feature = "claude-windows-installation-lab")]
pub mod installation;

#[cfg(feature = "claude-windows-tracked-external-lab")]
pub mod foreground;

#[cfg(feature = "claude-windows-tracked-external-lab")]
pub mod desktop;

/// Verify the complete product/native store for the exact retained live SID.
/// F01 owns its writer lease independently; this is only an ACL gate.
#[cfg(feature = "claude-windows-acl-lab")]
pub fn verify_product_store(principal: &principal::Principal, root: &std::path::Path) -> Result<(), Error> {
    let checked = canonical(root, false)?;
    if checked != root { return Err(Error::Path); }
    principal.recheck()?;
    acl::check_store(principal, &checked)?;
    principal.recheck()
}

/// Read-only canonical product store check; no foreground launcher feature.
#[cfg(feature="claude-windows-acl-lab")]
pub fn canonical_product_store(principal:&principal::Principal,root:&std::path::Path)->Result<std::path::PathBuf,Error>{
    let root=canonical(root,false)?;
    verify_product_store(principal,&root)?;
    Ok(root)
}

#[cfg(feature="claude-windows-ipc-lab")]
mod secure_pipe;
#[cfg(feature="claude-windows-ipc-lab")]
mod pipe_peer;
#[cfg(feature="windows-product-ipc")]
pub mod product_pipe;

#[cfg(feature="claude-windows-tracked-external-lab")]
pub mod controller;
