//! Physical skill package import/export for a host-authorized, quiescent
//! directory. Does not provide a sandbox: host must independently enforce ACLs,
//! prevent concurrent writers/path substitution and authorize destinations.
use super::{OwnedPackage, OwnedResource};
use crate::skills::{Error, studio};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

const MAX_FILES: usize = 128;
const MAX_DIRS: usize = 256;
const MAX_SOURCE: usize = 256 * 1024;
const MAX_RESOURCE: usize = 2 * 1024 * 1024;
const MAX_PACKAGE: usize = 8 * 1024 * 1024;
#[derive(Debug)]
pub enum IoError {
    Io(io::Error),
    Skill(Error),
    UnsafePath,
    Changed,
    DestinationExists,
    PublishedDurabilityUnknown,
}
impl From<io::Error> for IoError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<Error> for IoError {
    fn from(e: Error) -> Self {
        Self::Skill(e)
    }
}
type Result<T> = std::result::Result<T, IoError>;

fn checked(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(IoError::UnsafePath);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(IoError::UnsafePath);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() != 1 {
            return Err(IoError::UnsafePath);
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(IoError::UnsafePath);
    }
    Ok(meta)
}
pub(super) fn ancestors(path: &Path) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    if absolute
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(IoError::UnsafePath);
    }
    for p in absolute.ancestors() {
        if !checked(p)?.is_dir() {
            return Err(IoError::UnsafePath);
        }
    }
    Ok(())
}
pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let before = checked(path)?;
    if !before.is_file() {
        return Err(IoError::UnsafePath);
    }
    if before.len() > limit as u64 {
        return Err(Error::Limit.into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::Limit.into());
    }
    let after = checked(path)?;
    if !after.is_file()
        || before.len() != bytes.len() as u64
        || after.len() != before.len()
        || before.modified()? != after.modified()?
    {
        return Err(IoError::Changed);
    }
    Ok(bytes)
}
fn name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|p| p.to_str())
        .map(str::to_owned)
        .ok_or(IoError::UnsafePath)
}
/// Read a standalone SKILL.md, with explicitly supplied portable skill name.
/// Does not automatically read neighboring files.
pub fn import_file(path: &Path, skill_name: &str, origin: &str) -> Result<OwnedPackage> {
    if name(path)? != "SKILL.md" {
        return Err(IoError::UnsafePath);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ancestors(parent)?;
    let source = String::from_utf8(read(path, MAX_SOURCE)?).map_err(|_| Error::Invalid)?;
    let package = OwnedPackage {
        name: skill_name.into(),
        origin: origin.into(),
        source,
        resources: Vec::new(),
    };
    package.with_package(studio::review_package)?;
    Ok(package)
}
fn walk(
    root: &Path,
    prefix: &str,
    depth: usize,
    dirs: &mut usize,
    total: &mut usize,
    resources: &mut Vec<OwnedResource>,
) -> Result<()> {
    if depth > 16 {
        return Err(Error::Limit.into());
    }
    *dirs = dirs.checked_add(1).ok_or(Error::Limit)?;
    if *dirs > MAX_DIRS {
        return Err(Error::Limit.into());
    }
    for item in fs::read_dir(root)? {
        let item = item?;
        let leaf = name(&item.path())?;
        if prefix.is_empty() && leaf == "SKILL.md" {
            continue;
        }
        let relative = if prefix.is_empty() {
            leaf
        } else {
            format!("{prefix}/{leaf}")
        };
        // Apply the package path policy before reading any resource bytes.
        studio::resource_path(&relative)?;
        let meta = checked(&item.path())?;
        if meta.is_dir() {
            walk(&item.path(), &relative, depth + 1, dirs, total, resources)?;
        } else {
            if resources.len() >= MAX_FILES {
                return Err(Error::Limit.into());
            }
            let limit = MAX_RESOURCE.min(MAX_PACKAGE.checked_sub(*total).ok_or(Error::Limit)?);
            let bytes = read(&item.path(), limit)?;
            *total = total.checked_add(bytes.len()).ok_or(Error::Limit)?;
            resources.push(OwnedResource {
                path: relative,
                bytes,
            });
        }
    }
    Ok(())
}
/// Strict directory import. Empty directories are not part of the portable
/// format; rejected files fail the whole import instead of silently omitting.
pub fn import_directory(root: &Path, origin: &str) -> Result<OwnedPackage> {
    ancestors(root)?;
    let skill_name = name(root)?;
    let mut package = import_file(&root.join("SKILL.md"), &skill_name, origin)?;
    let mut dirs = 0;
    let mut total = package.source.len();
    walk(root, "", 0, &mut dirs, &mut total, &mut package.resources)?;
    package.resources.sort_by(|a, b| a.path.cmp(&b.path));
    package.with_package(studio::review_package)?;
    Ok(package)
}
fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
/// Export into a new host-owned staging directory. Never overwrite or merge.
/// On failure staging may remain partial; host must discard it, not publish.
/// Windows ACL verification and atomic final publication belong to the host.
pub fn export_new(
    parent: &Path,
    package: &OwnedPackage,
    expected_review: &str,
) -> Result<std::path::PathBuf> {
    let review = package.with_package(studio::review_package)?;
    if review.review_sha256 != expected_review {
        return Err(Error::Stale.into());
    }
    ancestors(parent)?;
    let root = parent.join(&package.name);
    private_dir(&root)?;
    write_new(&root.join("SKILL.md"), package.source.as_bytes())?;
    for resource in &package.resources {
        let mut target = root.clone();
        let mut parts = resource.path.split('/').peekable();
        while let Some(part) = parts.next() {
            target.push(part);
            if parts.peek().is_some() {
                match private_dir(&target) {
                    Ok(()) => (),
                    Err(IoError::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists => {
                        if !checked(&target)?.is_dir() {
                            return Err(IoError::UnsafePath);
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        write_new(&target, &resource.bytes)?;
    }
    let imported = import_directory(&root, &package.origin)?;
    if imported.with_package(studio::review_package)? != review {
        return Err(IoError::Changed);
    }
    Ok(root)
}

/// Publish a reviewed directory from same-filesystem staging. The caller holds
/// an exclusive private parent lease throughout (including against external
/// writers); std rename is not a portable no-replace directory primitive.
#[cfg(feature = "skill-studio-storage")]
pub(super) fn publish_directory(
    parent: &Path,
    package: &OwnedPackage,
    expected: &str,
) -> Result<std::path::PathBuf> {
    ancestors(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if checked(parent)?.permissions().mode() & 0o077 != 0 {
            return Err(IoError::UnsafePath);
        }
    }
    let review = package.with_package(studio::review_package)?;
    if review.review_sha256 != expected {
        return Err(Error::Stale.into());
    }
    let destination = parent.join(&package.name);
    fn require_absent(path: &Path) -> Result<()> {
        match fs::symlink_metadata(path) {
            Ok(_) => Err(IoError::DestinationExists),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    require_absent(&destination)?;
    let staging = tempfile::Builder::new()
        .prefix(".skill-stage-")
        .tempdir_in(parent)?;
    let root = export_new(staging.path(), package, expected)?;
    #[cfg(unix)]
    {
        // Sync the directory tree bottom-up, after individual file fsyncs.
        fn sync_dirs(path: &Path) -> Result<()> {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if checked(&entry.path())?.is_dir() {
                    sync_dirs(&entry.path())?;
                }
            }
            fs::File::open(path)?.sync_all()?;
            Ok(())
        }
        sync_dirs(&root)?;
        fs::File::open(staging.path())?.sync_all()?;
    }
    require_absent(&destination)?;
    fs::rename(&root, &destination)?;
    #[cfg(unix)]
    {
        if fs::File::open(parent).and_then(|f| f.sync_all()).is_err() {
            return Err(IoError::PublishedDurabilityUnknown);
        }
    }
    // Windows directory fsync / ACL verification remains a host obligation.
    Ok(destination)
}
