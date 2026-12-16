//! Physical preflight primitives for a future contained native terminal.
//! Never reads Claude configuration contents, credentials, or environment.
//! No process starts here. The native host must enforce isolation and review
//! effective managed/project configuration and entitlement independently.
use super::{Target, Verified};
use crate::{AccountKey, AccountState, Billing};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PROFILES: usize = 64;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Path,
    Io,
    Changed,
    Limit,
    Account,
    Overlap,
    Platform,
}

/// Windows has multiple lexical spellings for the same drive path. This
/// conservative key covers drive prefixes and Unicode case variants; it
/// does NOT establish filesystem identity, ACLs or OS ordinal equivalence.
#[cfg(windows)]
fn windows_path_key(path: &Path) -> Option<Vec<String>> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
        _ => return None, // UNC, device namespace and volume aliases are not admitted
    };
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return None;
    }
    let mut key = vec![char::from(drive).to_string()];
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        let name = name.to_str()?;
        if name.is_empty()
            || name.ends_with('.')
            || name.ends_with(' ')
            || name.contains(':')
            || name.chars().any(char::is_control)
        {
            return None;
        }
        // DOS device basenames are reserved even when an extension is
        // present. Reject them rather than let Win32 reinterpret a path.
        let upper = name.to_uppercase();
        let base = upper.split('.').next()?;
        if matches!(base, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || base
                .strip_prefix("COM")
                .or_else(|| base.strip_prefix("LPT"))
                .is_some_and(|tail| {
                    matches!(
                        tail,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return None;
        }
        // Avoid obvious short-name aliases for retained paths that no
        // longer exist. This is intentionally conservative, not proof of
        // ordinal filesystem equivalence.
        if name.contains('~') {
            return None;
        }
        key.push(upper);
    }
    Some(key)
}
fn path_shape(path: &Path) -> bool {
    if !super::valid_absolute(path)
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::CurDir))
    {
        return false;
    }
    #[cfg(windows)]
    {
        windows_path_key(path).is_some()
    }
    #[cfg(not(windows))]
    {
        true
    }
}
/// Directional lexical ancestry. For Windows this uses the same conservative
/// case-folded drive key on both live and retired paths.
fn within(path: &Path, ancestor: &Path) -> bool {
    #[cfg(windows)]
    {
        match (windows_path_key(path), windows_path_key(ancestor)) {
            (Some(p), Some(a)) => p.starts_with(&a),
            _ => false,
        }
    }
    #[cfg(not(windows))]
    {
        path.starts_with(ancestor)
    }
}
pub(super) fn overlap(a: &Path, b: &Path) -> bool {
    !path_shape(a) || !path_shape(b) || within(a, b) || within(b, a)
}
pub(super) fn canonical(path: &Path, file: bool) -> Result<PathBuf, Error> {
    if !path_shape(path) {
        return Err(Error::Path);
    }
    // Inspect the lexical ancestors before canonicalization, which can hide
    // junctions and intermediate symlinks. No raw handles or shell commands.
    // The host still needs pinned physical identity and ACL checks.
    for (index, ancestor) in path.ancestors().enumerate() {
        if !ancestor.is_absolute() {
            continue;
        }
        let metadata = fs::symlink_metadata(ancestor).map_err(|_| Error::Io)?;
        if metadata.file_type().is_symlink()
            || (index == 0 && file && !metadata.is_file())
            || ((index != 0 || !file) && !metadata.is_dir())
        {
            return Err(Error::Path);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(Error::Path);
            }
        }
    }
    let actual = fs::canonicalize(path).map_err(|_| Error::Io)?;
    if actual != path || !path_shape(&actual) {
        return Err(Error::Path);
    }
    Ok(actual)
}

/// Streaming hash of an existing explicitly reviewed native executable.
/// No PATH lookup or invocation. Recheck size and path after reading.
/// This is integrity observation, not signature or publisher verification.
pub fn binary_sha256(path: &Path) -> Result<[u8; 32], Error> {
    let path = canonical(path, true)?;
    #[cfg(windows)]
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(Error::Platform);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&path)
            .map_err(|_| Error::Io)?
            .permissions()
            .mode()
            & 0o111
            == 0
        {
            return Err(Error::Platform);
        }
    }
    let mut file = File::open(&path).map_err(|_| Error::Io)?;
    let before = file.metadata().map_err(|_| Error::Io)?;
    if before.len() == 0 || before.len() > MAX_BINARY_BYTES {
        return Err(Error::Limit);
    }
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|_| Error::Io)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or(Error::Limit)?;
        if total > MAX_BINARY_BYTES {
            return Err(Error::Limit);
        }
        hash.update(&buf[..n]);
    }
    let after = file.metadata().map_err(|_| Error::Io)?;
    let current = fs::metadata(canonical(&path, true)?).map_err(|_| Error::Io)?;
    if total != before.len()
        || before.len() != after.len()
        || after.len() != current.len()
        || before.modified().map_err(|_| Error::Io)? != after.modified().map_err(|_| Error::Io)?
        || after.modified().map_err(|_| Error::Io)? != current.modified().map_err(|_| Error::Io)?
    {
        return Err(Error::Changed);
    }
    Ok(hash.finalize().into())
}

/// Native config directories must be preprovisioned by the trusted host.
/// No copying or creation of credentials; the official CLI owns its login.
#[derive(Clone, PartialEq, Eq)]
pub struct Profile {
    account: AccountKey,
    home: PathBuf,
    config: PathBuf,
    temp: PathBuf,
}
impl Profile {
    pub fn new(
        account: AccountKey,
        home: &Path,
        config: &Path,
        temp: &Path,
    ) -> Result<Self, Error> {
        let home = canonical(home, false)?;
        let config = canonical(config, false)?;
        let temp = canonical(temp, false)?;
        Self::from_metadata(account, home, config, temp)
    }
    // Only catalogue restore uses this. It never grants physical admission:
    // stale paths can be listed/removed; select still revalidates the filesystem.
    fn from_metadata(
        account: AccountKey,
        home: PathBuf,
        config: PathBuf,
        temp: PathBuf,
    ) -> Result<Self, Error> {
        if [&home, &config, &temp].iter().any(|path| !path_shape(path)) {
            return Err(Error::Path);
        }
        if within(&home, &config)
            || within(&home, &temp)
            || !within(&config, &home)
            || !within(&temp, &home)
            || overlap(&config, &temp)
        {
            return Err(Error::Overlap);
        }
        Ok(Self {
            account,
            home,
            config,
            temp,
        })
    }
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    fn check(&self) -> Result<(), Error> {
        let current = Self::new(self.account.clone(), &self.home, &self.config, &self.temp)?;
        if &current != self {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

/// Exact account-to-directory registry for one daemon incarnation.
/// Overlapping directories are denied even for distinct accounts.
#[derive(Clone)]
pub struct Profiles {
    values: Vec<Profile>,
    #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
    private_windows: Option<ai_domain::OwnerId>,
}
impl Default for Profiles {
    fn default() -> Self {
        Self::new()
    }
}
impl Profiles {
    pub fn new() -> Self {
        Self {
            values: Vec::new(),
            #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
            private_windows: None,
        }
    }
    #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
    fn require_windows_private(&mut self, owner: ai_domain::OwnerId) {
        self.private_windows = Some(owner);
    }
    pub fn register(&mut self, profile: Profile) -> Result<(), Error> {
        profile.check()?;
        self.restore(profile)
    }
    fn restore(&mut self, profile: Profile) -> Result<(), Error> {
        if profile.account.provider.as_str() != "claude" {
            return Err(Error::Account);
        }
        if self.values.iter().any(|p| p.account == profile.account) {
            return Err(Error::Account);
        }
        if self.values.iter().any(|p| overlap(&p.home, &profile.home)) {
            return Err(Error::Overlap);
        }
        if self.values.len() >= MAX_PROFILES {
            return Err(Error::Limit);
        }
        self.values.push(profile);
        Ok(())
    }
    pub fn select(&self, account: &AccountKey) -> Result<&Profile, Error> {
        let p = self
            .values
            .iter()
            .find(|p| &p.account == account)
            .ok_or(Error::Account)?;
        p.check()?;
        #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
        if let Some(owner) = &self.private_windows {
            if &account.owner != owner { return Err(Error::Account); }
            for path in [&p.home, &p.config, &p.temp] {
                catalog::windows::acl::check_private_directory(owner, path).map_err(|_| Error::Path)?;
            }
            for path in [p.home.join("AppData"), p.home.join("AppData").join("Local"), p.home.join("AppData").join("Roaming")] {
                let path = canonical(&path, false)?;
                if !within(&path, &p.home) || overlap(&path, &p.config) || overlap(&path, &p.temp) {
                    return Err(Error::Overlap);
                }
                catalog::windows::acl::check_private_directory(owner, &path).map_err(|_| Error::Path)?;
            }
        }
        Ok(p)
    }
}

/// Reviewed native process specification. No general env map or caller-supplied
/// arguments. This is intentionally not a spawn capability. Host must supply
/// required OS variables from independently reviewed platform configuration,
/// never from arbitrary inherited environment or secret-bearing overrides.
#[derive(Clone, PartialEq, Eq)]
pub struct Prepared {
    target: Target,
    profile: Profile,
}
impl Prepared {
    pub fn verify(verified: &Verified, profiles: &Profiles, now_ms: u64) -> Result<Self, Error> {
        if verified.account.state != AccountState::Active
            || verified.account.billing != Billing::Subscription
            || verified.account.key.owner != verified.account.scope.owner
            || verified.observed_at_ms > now_ms
            || now_ms >= verified.valid_until_ms
            || now_ms >= verified.account.valid_until_ms
            || verified.valid_until_ms > verified.account.valid_until_ms
        {
            return Err(Error::Account);
        }
        let profile = profiles.select(&verified.account.key)?;
        let exe = canonical(verified.target.executable(), true)?;
        let cwd = canonical(verified.target.workspace(), false)?;
        if profiles.values.iter().any(|p| overlap(&p.home, &cwd) || within(&exe, &p.home)) || within(&exe, &cwd) {
            return Err(Error::Overlap);
        }
        if binary_sha256(&exe)? != verified.target.executable_sha256 {
            return Err(Error::Changed);
        }
        Ok(Self {
            target: verified.target.clone(),
            profile: profile.clone(),
        })
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn executable(&self) -> &Path {
        self.target.executable()
    }
    pub fn cwd(&self) -> &Path {
        self.target.workspace()
    }
    pub fn config_dir(&self) -> &Path {
        &self.profile.config
    }
    pub fn args(&self) -> &[&str] {
        &[]
    }
    pub fn account(&self) -> &AccountKey {
        self.profile.account()
    }
    /// Allowlist only; caller MUST clear inherited env first. These variables
    /// are config path candidates, not proof of OS credential-store isolation.
    pub fn environment(&self) -> Vec<(&'static str, &Path)> {
        #[cfg(windows)]
        {
            vec![
                ("USERPROFILE", &self.profile.home),
                ("CLAUDE_CONFIG_DIR", &self.profile.config),
                ("TEMP", &self.profile.temp),
                ("TMP", &self.profile.temp),
            ]
        }
        #[cfg(not(windows))]
        {
            vec![
                ("HOME", &self.profile.home),
                ("CLAUDE_CONFIG_DIR", &self.profile.config),
                ("TMPDIR", &self.profile.temp),
            ]
        }
    }
    pub fn revalidate(
        &self,
        verified: &Verified,
        profiles: &Profiles,
        now_ms: u64,
    ) -> Result<(), Error> {
        if &Self::verify(verified, profiles, now_ms)? != self {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

/// Offline metadata catalogue and explicit authorized account selection.
pub mod catalog;
/// Redacted external CLI diagnostics; never an authorization source.
pub mod status;
/// Local human-operated foreground mode, distinct from managed custody.
#[cfg(target_os = "linux")]
pub mod external;
