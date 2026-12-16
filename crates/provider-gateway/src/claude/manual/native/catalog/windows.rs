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
