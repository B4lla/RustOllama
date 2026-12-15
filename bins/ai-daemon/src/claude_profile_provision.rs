//! Shared private native profile provisioning for the offline and product owners.
//! Caller holds the originating instance and native catalog leases.
use ai_provider_gateway::{AccountKey,claude::manual::native::{Profile,catalog::Catalog}};
use std::{fs,io,os::unix::fs::DirBuilderExt,path::Path};
fn error(e:impl std::fmt::Debug)->io::Error{io::Error::other(format!("Claude profile provisioning refused: {e:?}"))}
fn create_private(path: &Path) -> Result<(), io::Error> {
    fs::DirBuilder::new().mode(0o700).create(path)
}
/// Create empty isolated directories; never adopt or delete existing paths.
/// If a subsequent write fails, preserve the directories for manual review.
pub fn provision(dir: &Path, catalog: &mut Catalog, account: AccountKey) -> Result<(), io::Error> {
    if catalog.accounts().map_err(error)?.contains(&account) {
        return Err(error("profile already registered"));
    }
    // Reject non-normal account path components before any mkdir. The
    // account ID is a logical identifier, never a path traversal capability.
    let mut components = Path::new(account.account.as_str()).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(error("invalid account directory component"));
    }
    let parent = dir.join("claude-profile-homes");
    match create_private(&parent) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if ai_ipc::linux::checked_directory(&parent).map_err(error)? != parent {
        return Err(error("noncanonical profile parent"));
    }
    let home = parent.join(account.account.as_str());
    create_private(&home)?;
    let config = home.join("config");
    let temp = home.join("temp");
    create_private(&config)?;
    create_private(&temp)?;
    for path in [&home, &config, &temp] {
        if ai_ipc::linux::checked_directory(path).map_err(error)? != *path {
            return Err(error("noncanonical profile path"));
        }
    }
    let profile = Profile::new(account, &home, &config, &temp).map_err(error)?;
    catalog.register(profile).map_err(error)
}
