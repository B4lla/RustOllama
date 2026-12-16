//! Offline Claude profile metadata, serialized by the same journal lease as
//! native sessions. Only trusted daemon/maintenance callers may use this.
//! Paths and opaque account IDs are private metadata, not credentials.
//! No login, deletion of native files, or authorization from saved metadata.
use super::super::{
    EpochId,
    authorization::{self, Authority, Pin},
    config_review,
    dispatch::{self, NativeDispatcher},
    host::Platform,
    journal::{self, Journal},
};
use super::{
    Error as NativeError, MAX_PROFILES, Prepared, Profile, Profiles, canonical, overlap,
    path_shape, within,
};
use crate::{AccountId, AccountKey, ProviderId, Scope};
use ai_domain::OwnerId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const NAME: &str = "claude-profiles-v1.json";
const STAGING: &str = "claude-profiles-v1.pending";
const EXTERNAL: &str = "claude-external-run-v1.pending";
#[cfg(windows)]
mod fixed_fence;
#[cfg(all(windows, feature = "claude-windows-principal-lab"))]
pub mod windows;
const MAX_BYTES: usize = 1024 * 1024;
// Defensive metadata bound, not a product quota. No implicit eviction.
const MAX_RETIRED: usize = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Busy,
    Identity,
    Missing,
    Corrupt,
    Path,
    Io,
    Uncertain,
    Clock,
    Native(NativeError),
    Config(config_review::Error),
    Authorization(authorization::Error),
}
impl From<NativeError> for Error {
    fn from(e: NativeError) -> Self {
        Self::Native(e)
    }
}
impl From<authorization::Error> for Error {
    fn from(e: authorization::Error) -> Self {
        Self::Authorization(e)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    account: String,
    home: PathBuf,
    config: PathBuf,
    temp: PathBuf,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u16,
    owner: String,
    profiles: Vec<Record>,
    #[serde(default)]
    retired_homes: Vec<PathBuf>,
}
struct Decoded {
    profiles: Profiles,
    retired_homes: Vec<PathBuf>,
}
fn retired_path(root: &Path, path: &Path) -> Result<(), Error> {
    if !path_shape(path) || within(root, path) {
        return Err(Error::Path);
    }
    Ok(())
}
fn check_retired(root: &Path, profiles: &Profiles, retired: &[PathBuf]) -> Result<(), Error> {
    if retired.len() > MAX_RETIRED {
        return Err(Error::Native(NativeError::Limit));
    }
    for (index, path) in retired.iter().enumerate() {
        retired_path(root, path)?;
        if retired[..index].iter().any(|old| overlap(old, path))
            || profiles
                .values
                .iter()
                .any(|profile| overlap(&profile.home, path))
        {
            return Err(Error::Native(NativeError::Overlap));
        }
    }
    Ok(())
}

fn root_check(root: &Path) -> Result<(), Error> {
    canonical(root, false).map_err(|_| Error::Path)?;
    let meta = fs::symlink_metadata(root).map_err(|_| Error::Path)?;
    if !meta.is_dir() {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return Err(Error::Path);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Path);
        }
    }
    Ok(())
}
fn checked_file(root: &Path, path: &Path) -> Result<bool, Error> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(Error::Io),
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let parent = fs::metadata(root).map_err(|_| Error::Io)?;
        if meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.uid() != parent.uid() {
            return Err(Error::Path);
        }
    }
    #[cfg(windows)]
    {
        let _ = root;
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Path);
        }
    }
    Ok(true)
}
fn verify_open(root: &Path, path: &Path, file: &File) -> Result<(), Error> {
    if !checked_file(root, path)? {
        return Err(Error::Uncertain);
    }
    journal::checked_open(file, path).map_err(|_| Error::Uncertain)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().map_err(|_| Error::Io)?;
        let parent = fs::metadata(root).map_err(|_| Error::Io)?;
        if m.mode() & 0o077 != 0 || m.nlink() != 1 || m.uid() != parent.uid() {
            return Err(Error::Path);
        }
    }
    Ok(())
}
/// Bounded read through the actual opened handle. Recheck permissions and
/// identity before and after reading, using the journal's platform options.
fn read_bounded(root: &Path, path: &Path) -> Result<Option<Vec<u8>>, Error> {
    root_check(root)?;
    if !checked_file(root, path)? {
        return Ok(None);
    }
    let mut file = journal::private_options()
        .read(true)
        .open(path)
        .map_err(|_| Error::Io)?;
    verify_open(root, path, &file)?;
    let before = file.metadata().map_err(|_| Error::Io)?;
    let mut raw = Vec::new();
    (&mut file)
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| Error::Io)?;
    let after = file.metadata().map_err(|_| Error::Io)?;
    verify_open(root, path, &file)?;
    root_check(root)?;
    if raw.len() > MAX_BYTES {
        return Err(Error::Corrupt);
    }
    if before.len() != after.len()
        || after.len() != raw.len() as u64
        || before.modified().map_err(|_| Error::Io)? != after.modified().map_err(|_| Error::Io)?
    {
        return Err(Error::Uncertain);
    }
    Ok(Some(raw))
}
fn read_catalog(root: &Path) -> Result<Option<Vec<u8>>, Error> {
    let raw = read_bounded(root, &root.join(NAME))?;
    if raw.as_ref().is_some_and(|b| b.is_empty()) {
        return Err(Error::Corrupt);
    }
    Ok(raw)
}
fn fingerprint(raw: &[u8]) -> [u8; 32] {
    Sha256::digest(raw).into()
}
/// All catalogue consumers share the native journal reservation. On Windows,
/// also respect the fixed external-session record used by the #24 controller.
fn reservation_available(journal: &Journal) -> Result<(), Error> {
    match journal.pending() {
        Ok(false) => Ok(()),
        Ok(true) => Err(Error::Busy),
        Err(_) => Err(Error::Uncertain),
    }
}
fn available(journal: &Journal) -> Result<(), Error> {
    reservation_available(journal)?;
    #[cfg(windows)]
    fixed_fence::check_idle(journal.root())?;
    Ok(())
}
fn decode_catalog(root: &Path, owner: &OwnerId, raw: Option<&[u8]>) -> Result<Decoded, Error> {
    let mut profiles = Profiles::new();
    let mut retired_homes = Vec::new();
    if let Some(raw) = raw {
        let data: Document = serde_json::from_slice(raw).map_err(|_| Error::Corrupt)?;
        if !matches!(data.version, 1 | 2)
            || data.profiles.len() > MAX_PROFILES
            || (data.version == 1 && !data.retired_homes.is_empty())
        {
            return Err(Error::Corrupt);
        }
        retired_homes = data.retired_homes;
        if data.owner != owner.as_str() {
            return Err(Error::Identity);
        }
        for item in data.profiles {
            let key = AccountKey {
                owner: owner.clone(),
                provider: ProviderId::parse("claude").map_err(|_| Error::Identity)?,
                account: AccountId::parse(&item.account).map_err(|_| Error::Corrupt)?,
            };
            let profile = Profile::from_metadata(key, item.home, item.config, item.temp)?;
            if within(root, &profile.home) {
                return Err(Error::Path);
            }
            profiles.restore(profile)?;
        }
    }

    check_retired(root, &profiles, &retired_homes)?;
    Ok(Decoded {
        profiles,
        retired_homes,
    })
}
/// Read only bounded interrupted metadata, never credential/config files.
/// Empty/invalid JSON staging is allowed for discard, never promotion.
fn read_staging(root: &Path) -> Result<Vec<u8>, Error> {
    read_bounded(root, &root.join(STAGING))?.ok_or(Error::Missing)
}
/// Private metadata digests only. Confirmation binds both the committed
/// snapshot (including absence) and exact staged bytes, not a path or action
/// string accepted from a model. A trusted offline operator must approve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscardReview {
    pub token: String,
    pub staged_bytes: usize,
    pub committed_exists: bool,
    pub committed_profiles: usize,
}
fn review_discard(journal: &Journal, owner: &OwnerId) -> Result<DiscardReview, Error> {
    available(journal)?;
    let root = journal.root();
    root_check(root)?;
    if checked_file(root, &root.join(EXTERNAL))? {return Err(Error::Busy);}
    let committed = read_catalog(root)?;
    let profiles = decode_catalog(root, owner, committed.as_deref())?;
    let staging = read_staging(root)?;
    journal.check_root().map_err(|_| Error::Uncertain)?;
    let mut hash = Sha256::new();
    hash.update(b"rustollama-claude-discard-staging-v1");
    hash.update((owner.as_str().len() as u64).to_le_bytes());
    hash.update(owner.as_str().as_bytes());
    if let Some(raw) = &committed {
        hash.update([1u8]);
        hash.update(fingerprint(raw));
    } else {
        hash.update([0u8]);
    }
    hash.update((staging.len() as u64).to_le_bytes());
    hash.update(fingerprint(&staging));
    let token = hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    Ok(DiscardReview {
        token,
        staged_bytes: staging.len(),
        committed_exists: committed.is_some(),
        committed_profiles: profiles.profiles.values.len(),
    })
}
/// Explicit offline maintenance. Holds the same journal lease as Catalog;
/// refuses unresolved process reservations and invalid committed metadata.
/// Never adopts staged bytes as a profile catalog.
pub struct StagingRecovery {
    journal: Journal,
    owner: OwnerId,
    review: DiscardReview,
}
impl StagingRecovery {
    pub fn inspect(journal: Journal, owner: OwnerId) -> Result<Self, Error> {
        let review = review_discard(&journal, &owner)?;
        Ok(Self {
            journal,
            owner,
            review,
        })
    }
    pub fn review(&self) -> &DiscardReview {
        &self.review
    }
    /// Discard just the reviewed interrupted staging file. Caller must
    /// independently authenticate operator and explicit discard confirmation.
    /// No automatic retry on unlink or directory sync failure.
    pub fn discard(self, confirmation: &str) -> Result<Catalog, Error> {
        if confirmation != self.review.token {
            return Err(Error::Identity);
        }
        if review_discard(&self.journal, &self.owner)? != self.review {
            return Err(Error::Uncertain);
        }
        let root = self.journal.root();
        let committed = read_catalog(root)?.as_deref().map(fingerprint);
        self.journal.check_root().map_err(|_| Error::Uncertain)?;
        if review_discard(&self.journal, &self.owner)? != self.review {
            return Err(Error::Uncertain);
        }
        #[cfg(windows)]
        fixed_fence::check_idle(root)?;
        fs::remove_file(root.join(STAGING)).map_err(|_| Error::Uncertain)?;
        self.journal.sync_parent().map_err(|_| Error::Uncertain)?;
        self.journal.check_root().map_err(|_| Error::Uncertain)?;
        if checked_file(root, &root.join(STAGING))?
            || read_catalog(root)?.as_deref().map(fingerprint) != committed
        {
            return Err(Error::Uncertain);
        }
        Catalog::open(self.journal, self.owner)
    }
}

/// External foreground fence review; no native release proof is created.
#[cfg(any(target_os="linux",windows))]
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ExternalReview{pub token:String}
#[cfg(any(target_os="linux",windows))]
fn external_review(journal:&Journal,owner:&OwnerId)->Result<ExternalReview,Error>{
    reservation_available(journal)?;
    let root=journal.root();
    root_check(root)?;
    if checked_file(root,&root.join(STAGING))?{return Err(Error::Uncertain);}
    let committed=read_catalog(root)?;
    decode_catalog(root,owner,committed.as_deref())?;
    // Even a partially written marker remains a fence. The token binds
    // exact current bytes, including an empty marker after interrupted IO.
    let legacy=read_bounded(root,&root.join(EXTERNAL))?;
    #[cfg(windows)]
    let (marker,stable)=match (legacy,fixed_fence::pending_bytes(root)?){
        (Some(_),Some(_))=>return Err(Error::Uncertain),
        (Some(raw),None)=>(raw,false),
        (None,Some(raw))=>(raw,true),
        (None,None)=>return Err(Error::Missing),
    };
    #[cfg(not(windows))]
    let (marker,stable)=(legacy.ok_or(Error::Missing)?,false);
    journal.check_root().map_err(|_|Error::Uncertain)?;
    let mut hash=Sha256::new();
    hash.update(b"rustollama-claude-external-review-v1");
    if stable{hash.update(b"fixed-state-v2");}
    hash.update((owner.as_str().len() as u64).to_le_bytes());hash.update(owner.as_str());
    if let Some(raw)=committed{hash.update([1]);hash.update(fingerprint(&raw));}else{hash.update([0]);}
    hash.update(fingerprint(&marker));
    let token=hash.finalize().iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
    Ok(ExternalReview{token})
}
/// Same metadata-only projection for a live foreground owner and an
/// independently reviewed retained fence. No new journal or admission.
#[cfg(target_os="linux")]
fn external_profile_status(journal:&Journal,owner:&OwnerId,review:&ExternalReview)
    ->Result<Vec<(ProfileStatus,bool)>,Error>{
    if external_review(journal,owner)?!=*review{return Err(Error::Uncertain);}
    let root=journal.root();
    let raw=read_catalog(root)?;
    let decoded=decode_catalog(root,owner,raw.as_deref())?;
    let rows=decoded.profiles.values.iter().map(|p|{
        let paths_available=p.check().is_ok();
        let private_paths_ready=paths_available&&private_profile_paths(root,p).is_ok();
        (ProfileStatus{account:p.account.clone(),paths_available},private_paths_ready)
    }).collect();
    if external_review(journal,owner)?!=*review{return Err(Error::Uncertain);}
    Ok(rows)
}
#[cfg(target_os="linux")]
pub struct ExternalRecovery{journal:Journal,owner:OwnerId,review:ExternalReview}
#[cfg(target_os="linux")]
impl ExternalRecovery{
    pub fn inspect(journal:Journal,owner:OwnerId)->Result<Self,Error>{
        let review=external_review(&journal,&owner)?;
        Ok(Self{journal,owner,review})
    }
    pub fn review(&self)->&ExternalReview{&self.review}
    /// Verify the retained fence without changing it or releasing the lease.
    pub fn revalidate(&self)->Result<(),Error>{
        if external_review(&self.journal,&self.owner)?!=self.review{return Err(Error::Uncertain);}
        Ok(())
    }
    /// Metadata-only inspection while the exact external fence is held.
    /// No Catalog::open, profile mutation, admission or release is permitted.
    pub fn profile_status(&self)->Result<Vec<(ProfileStatus,bool)>,Error>{
        external_profile_status(&self.journal,&self.owner,&self.review)
    }
    /// Trusted operator has independently checked all external processes
    /// and background sessions. A token alone is NOT evidence of absence.
    /// No signals, process adoption, or automatic release on child exit.
    pub fn release(self,confirmed:&str)->Result<Catalog,Error>{
        if confirmed!=self.review.token{return Err(Error::Identity);}
        if external_review(&self.journal,&self.owner)?!=self.review{return Err(Error::Uncertain);}
        let root=self.journal.root();
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        fs::remove_file(root.join(EXTERNAL)).map_err(|_|Error::Uncertain)?;
        self.journal.sync_parent().map_err(|_|Error::Uncertain)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        if checked_file(root,&root.join(EXTERNAL))?{return Err(Error::Uncertain);}
        Catalog::open(self.journal,self.owner)
    }
}

/// Native catalogue metadata, not an admission or identity decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStatus {
    pub account: AccountKey,
    pub paths_available: bool,
}
/// Common private-path observation for both idle and fenced metadata.
#[cfg(target_os="linux")]
fn private_profile_paths(root:&Path,p:&Profile)->Result<(),Error>{
    use std::os::unix::fs::MetadataExt;
    let uid=fs::metadata(root).map_err(|_|Error::Io)?.uid();
    for path in [&p.home,&p.config,&p.temp]{
        let m=fs::symlink_metadata(path).map_err(|_|Error::Io)?;
        if !m.is_dir()||m.uid()!=uid||m.mode()&0o077!=0{return Err(Error::Path);}
    }
    p.check()?;
    Ok(())
}
/// Owns the cooperative reservation lease. A live dispatcher cannot open the
/// same journal concurrently. Never open separate roots for the same daemon.
/// OS ACLs and hostile same-user replacement are external security gates.
pub struct Catalog {
    journal: Journal,
    owner: OwnerId,
    profiles: Profiles,
    retired_homes: Vec<PathBuf>,
    committed: Option<[u8; 32]>,
    fault: bool,
    #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
    windows_private: bool,
}
impl Catalog {
    pub fn open(journal: Journal, owner: OwnerId) -> Result<Self, Error> {
        available(&journal)?;
        let root = journal.root();
        root_check(root)?;
        if checked_file(root, &root.join(STAGING))? {
            return Err(Error::Uncertain);
        }
        if checked_file(root, &root.join(EXTERNAL))? { return Err(Error::Busy); }
        let raw = read_catalog(root)?;
        let Decoded {
            profiles,
            retired_homes,
        } = decode_catalog(root, &owner, raw.as_deref())?;
        let committed = raw.as_deref().map(fingerprint);
        journal.check_root().map_err(|_| Error::Uncertain)?;
        Ok(Self {
            journal,
            owner,
            profiles,
            retired_homes,
            committed,
            fault: false,
            #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
            windows_private: false,
        })
    }
    fn ready(&self) -> Result<(), Error> {
        if self.fault {
            return Err(Error::Uncertain);
        }
        available(&self.journal)?;
        root_check(self.journal.root())?;
        if checked_file(self.journal.root(), &self.journal.root().join(STAGING))? {
            return Err(Error::Uncertain);
        }
        if checked_file(self.journal.root(), &self.journal.root().join(EXTERNAL))? { return Err(Error::Busy); }
        if read_catalog(self.journal.root())?
            .as_deref()
            .map(fingerprint)
            != self.committed
        {
            return Err(Error::Uncertain);
        }
        self.journal.check_root().map_err(|_| Error::Uncertain)?;
        Ok(())
    }
    fn identity(&self, key: &AccountKey) -> Result<(), Error> {
        if key.owner != self.owner || key.provider.as_str() != "claude" {
            return Err(Error::Identity);
        }
        Ok(())
    }
    /// Account references only, without private paths or login assertions.
    pub fn accounts(&self) -> Result<Vec<AccountKey>, Error> {
        self.ready()?;
        Ok(self
            .profiles
            .values
            .iter()
            .map(|p| p.account.clone())
            .collect())
    }
    /// Filesystem availability only, never provider authentication status.
    /// Missing directories do not block inspection or explicit removal.
    pub fn status(&self) -> Result<Vec<ProfileStatus>, Error> {
        self.ready()?;
        let rows=self.profiles.values.iter().map(|p| ProfileStatus{
            account:p.account.clone(),
            paths_available:p.check().is_ok(),
        }).collect();
        self.ready()?;
        Ok(rows)
    }
    /// Offline settings inventory for an exact registered account. Returns
    /// only categories and typed declarations, never effective settings,
    /// native login status, file contents or account entitlement. The caller
    /// must authenticate the operator and trusted workspace/managed paths.
    pub fn inspect_settings(
        &self,
        key: &AccountKey,
        workspace: &Path,
        managed: Option<&Path>,
    ) -> Result<config_review::Inventory, Error> {
        self.ready()?;
        self.identity(key)?;
        let profile = self.profiles.select(key)?;
        let workspace = canonical(workspace, false)?;
        if overlap(&profile.home, &workspace) || overlap(self.journal.root(), &workspace) {
            return Err(Error::Path);
        }
        let managed = managed.map(|path| canonical(path, false)).transpose()?;
        if managed.as_ref().is_some_and(|path| {
            overlap(path, &profile.home)
                || overlap(path, self.journal.root())
                || overlap(path, &workspace)
        }) {
            return Err(Error::Path);
        }
        let roots = config_review::Roots::new(&profile.config, &workspace, managed.as_deref())
            .map_err(Error::Config)?;
        let inventory = config_review::Inventory::scan(&roots).map_err(Error::Config)?;
        self.ready()?;
        profile.check()?;
        inventory.recheck().map_err(Error::Config)?;
        self.ready()?;
        Ok(inventory)
    }
    /// Check the exact selected profile against its retained journal owner.
    #[cfg(target_os = "linux")]
    pub fn check_private_profile(&self, key: &AccountKey) -> Result<(), Error> {
        self.ready()?;
        self.check_private_paths(key)?;
        self.ready()
    }
    #[cfg(target_os = "linux")]
    fn check_private_paths(&self,key:&AccountKey)->Result<(),Error>{
        self.identity(key)?;
        let p=self.profiles.select(key)?;
        private_profile_paths(self.journal.root(),p)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)
    }
    /// Paths are private local metadata. Only display them to the human
    /// operator for use in the official CLI, never to a model or network.
    #[cfg(target_os="linux")]
    pub fn external_paths(&self,key:&AccountKey)->Result<super::status::ExternalPaths,Error>{
        self.check_private_profile(key)?;
        let p=self.profiles.select(key)?;
        let result=super::status::ExternalPaths{
            home:p.home.clone(),config:p.config.clone(),temp:p.temp.clone()
        };
        self.check_private_profile(key)?;
        Ok(result)
    }
    /// Construct a human-only external CLI preview for one registered
    /// profile. No spawn, authorization, managed session or login effect.
    #[cfg(target_os="linux")]
    pub fn external_launch_preview(&self,key:&AccountKey,executable:&Path,workspace:&Path,
        mode:super::external::Mode)->Result<super::external::Preview,Error>{
        self.external_launch_preview_scoped(key,executable,Some(workspace),mode)
    }
    /// Account-only actions run in the selected private home, never a
    /// conversation. A legacy supplied workspace is still checked but
    /// cannot change cwd. Open/resume always require an explicit workspace.
    #[cfg(target_os="linux")]
    pub fn external_launch_preview_scoped(&self,key:&AccountKey,executable:&Path,workspace:Option<&Path>,
        mode:super::external::Mode)->Result<super::external::Preview,Error>{
        let paths=self.external_paths(key)?;
        let executable=canonical(executable,true)?;
        if within(&executable,self.journal.root())||
            self.profiles.values.iter().any(|p|within(&executable,&p.home))||
            self.retired_homes.iter().any(|home|within(&executable,home)){
            return Err(Error::Path);
        }
        let workspace=workspace.map(|p|canonical(p,false)).transpose()?;
        if let Some(workspace)=workspace.as_ref(){
            if overlap(self.journal.root(),workspace)||within(&executable,workspace)||
                self.profiles.values.iter().any(|p|overlap(&p.home,workspace))||
                self.retired_homes.iter().any(|home|overlap(home,workspace)){
                return Err(Error::Path);
            }
        }
        let cwd=if mode.account_only(){paths.home.clone()}else{workspace.ok_or(Error::Path)?};
        let preview=super::external::Preview::new(paths,&executable,&cwd,mode)?;
        self.check_private_profile(key)?;
        Ok(preview)
    }
    /// Persist the external-run fence BEFORE a foreground spawn. No
    /// automatic release, even on a failed spawn or successful child exit.
    /// Keep this Catalog alive until the direct child's wait completes.
    #[cfg(target_os="linux")]
    pub fn begin_external_run(&mut self,key:&AccountKey)->Result<(),Error>{
        self.check_private_profile(key)?;
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        let result=(||{
            let root=self.journal.root();let path=root.join(EXTERNAL);
            let mut file=journal::private_options().write(true).create_new(true)
                .open(&path).map_err(|_|Error::Io)?;
            verify_open(root,&path,&file)?;
            self.journal.check_root().map_err(|_|Error::Uncertain)?;
            file.write_all(&nonce).and_then(|()|file.sync_all()).map_err(|_|Error::Io)?;
            verify_open(root,&path,&file)?;
            drop(file);
            self.journal.sync_parent().map_err(|_|Error::Uncertain)?;
            self.journal.check_root().map_err(|_|Error::Uncertain)?;
            if read_bounded(root,&path)?.as_deref()!=Some(nonce.as_slice())||
                read_catalog(root)?.as_deref().map(fingerprint)!=self.committed{
                return Err(Error::Uncertain);
            }
            Ok(())
        })();
        // This instance must never perform another profile operation after
        // attempting to publish a fence, regardless of partial IO.
        self.fault=true;
        result
    }
    /// Review the exact published external fence without reopening or
    /// releasing its journal lease. Only the diagnostic owner uses this.
    #[cfg(target_os="linux")]
    pub(super) fn diagnostic_fence(&self,key:&AccountKey)->Result<ExternalReview,Error>{
        if !self.fault||read_catalog(self.journal.root())?.as_deref().map(fingerprint)!=self.committed{
            return Err(Error::Uncertain);
        }
        self.check_private_paths(key)?;
        external_review(&self.journal,&self.owner)
    }
    /// Only the exact live foreground owner may inspect this fenced
    /// catalogue. No profile mutation, authentication or release.
    #[cfg(target_os="linux")]
    pub(super) fn foreground_profile_status(&self,key:&AccountKey,review:&ExternalReview)
        ->Result<Vec<(ProfileStatus,bool)>,Error>{
        if self.diagnostic_fence(key)?!=*review{return Err(Error::Uncertain);}
        external_profile_status(&self.journal,&self.owner,review)
    }
    /// A report supplied by a human is diagnostic, not trusted evidence.
    /// No account authentication, session admission or credential import.
    pub fn inspect_auth_report(&self,key:&AccountKey,raw:&[u8],exit_code:i32)
        ->Result<super::status::Report,Error>{
        self.ready()?;self.identity(key)?;
        let profile=self.profiles.select(key)?;
        let result=super::status::decode(raw,exit_code,&profile.config)
            .map_err(|_|Error::Corrupt)?;
        profile.check()?;self.ready()?;
        Ok(result)
    }
    pub fn register(&mut self, profile: Profile) -> Result<(), Error> {
        self.ready()?;
        self.identity(profile.account())?;
        if within(self.journal.root(), &profile.home) {
            return Err(Error::Path);
        }
        let mut next = self.profiles.clone();
        next.register(profile)?;
        self.commit(next, self.retired_homes.clone())
    }
    /// Forget only the RustOllama registration; the user's native files,
    /// credentials and provider account remain untouched.
    pub fn remove(&mut self, key: &AccountKey) -> Result<(), Error> {
        self.ready()?;
        self.identity(key)?;
        let mut next = self.profiles.clone();
        let index = next
            .values
            .iter()
            .position(|p| &p.account == key)
            .ok_or(Error::Missing)?;
        let retired = next.values.remove(index).home;
        let mut retired_homes = self.retired_homes.clone();
        retired_homes.push(retired);
        self.commit(next, retired_homes)
    }
    fn commit(&mut self, next: Profiles, retired_homes: Vec<PathBuf>) -> Result<(), Error> {
        self.ready()?;
        check_retired(self.journal.root(), &next, &retired_homes)?;
        let document = Document {
            version: 2,
            owner: self.owner.as_str().into(),
            profiles: next
                .values
                .iter()
                .map(|p| Record {
                    account: p.account.account.as_str().into(),
                    home: p.home.clone(),
                    config: p.config.clone(),
                    temp: p.temp.clone(),
                })
                .collect(),
            retired_homes: retired_homes.clone(),
        };
        let raw = serde_json::to_vec(&document).map_err(|_| Error::Corrupt)?;
        if raw.len() > MAX_BYTES {
            return Err(Error::Corrupt);
        }
        let result = (|| {
            let root = self.journal.root();
            let path = root.join(NAME);
            let staged = root.join(STAGING);
            checked_file(root, &path)?;
            let ordinary = || journal::private_options().write(true).create_new(true)
                .open(&staged).map_err(|_| Error::Io);
            #[cfg(all(windows, feature = "claude-windows-acl-lab"))]
            let mut file = if self.windows_private {
                let principal = windows::principal::Principal::current()?;
                if principal.owner() != &self.owner { return Err(Error::Identity); }
                windows::acl::create_native_file(&principal, root, STAGING)?
            } else { ordinary()? };
            #[cfg(not(all(windows, feature = "claude-windows-acl-lab")))]
            let mut file = ordinary()?;
            verify_open(root, &staged, &file)?;
            self.journal.check_root().map_err(|_| Error::Uncertain)?;
            file.write_all(&raw)
                .and_then(|()| file.sync_all())
                .map_err(|_| Error::Io)?;
            verify_open(root, &staged, &file)?;
            drop(file);
            self.journal.check_root().map_err(|_| Error::Uncertain)?;
            if read_catalog(root)?.as_deref().map(fingerprint) != self.committed {
                return Err(Error::Uncertain);
            }
            // Verify exact candidate before rename; do not promote a
            // replaced staging file or silently adopt foreign content.
            if read_staging(root)? != raw {
                return Err(Error::Uncertain);
            }
            self.journal.check_root().map_err(|_| Error::Uncertain)?;
            #[cfg(windows)]
            fixed_fence::check_idle(root)?;
            fs::rename(&staged, &path).map_err(|_| Error::Io)?;
            self.journal.sync_parent().map_err(|_| Error::Uncertain)?;
            self.journal.check_root().map_err(|_| Error::Uncertain)?;
            if checked_file(root, &staged)?
                || read_catalog(root)?.as_deref() != Some(raw.as_slice())
            {
                return Err(Error::Uncertain);
            }
            // Windows rename still requires releasing no-delete handles;
            // this is cooperative fencing, not an atomic hostile-user CAS.
            Ok(())
        })();
        if let Err(e) = result {
            self.fault = true;
            return Err(e);
        }
        self.committed = Some(fingerprint(&raw));
        self.profiles = next;
        self.retired_homes = retired_homes;
        Ok(())
    }
    /// Explicit exact selection from a fresh trusted native observation.
    /// No account rotation, saved login state, API or extra-charge fallback.
    /// The catalog consumes its lease into the selected dispatcher.
    pub fn select<A: Authority>(
        self,
        key: &AccountKey,
        scope: &Scope,
        mut authority: A,
        mut clock: impl FnMut() -> Result<u64, Error>,
    ) -> Result<Selection<A>, Error> {
        self.ready()?;
        self.identity(key)?;
        if scope.owner != self.owner {
            return Err(Error::Identity);
        }
        let selected = self.profiles.select(key)?;
        if self
            .retired_homes
            .iter()
            .any(|home| overlap(home, &selected.home))
        {
            return Err(Error::Native(NativeError::Overlap));
        }
        let before = clock()?;
        let observed = authority.current(key, scope)?;
        let after = clock()?;
        if after < before {
            return Err(Error::Clock);
        }
        if &observed.verified.account.key != key || &observed.verified.account.scope != scope {
            return Err(Error::Identity);
        }
        let pin = Pin::new(observed, after)?;
        Prepared::verify(pin.verified(), &self.profiles, after)?;
        let now = clock()?;
        if now < after {
            return Err(Error::Clock);
        }
        let live = authority.current(key, scope)?;
        let final_now = clock()?;
        if final_now < now {
            return Err(Error::Clock);
        }
        pin.matches(&live, final_now)?;
        self.ready()?;
        Ok(Selection {
            journal: self.journal,
            profiles: self.profiles,
            pin,
            authority,
            now: final_now,
            committed: self.committed,
        })
    }
}
/// One selected account, the exact source and exclusive journal lease.
/// Only construct the strict staged native dispatcher; no launch here.
pub struct Selection<A: Authority> {
    journal: Journal,
    profiles: Profiles,
    pin: Pin,
    authority: A,
    now: u64,
    committed: Option<[u8; 32]>,
}
impl<A: Authority> Selection<A> {
    pub fn account(&self) -> &AccountKey {
        &self.pin.verified().account.key
    }
    pub fn scope(&self) -> &Scope {
        &self.pin.verified().account.scope
    }
    pub fn registration_ref(&self) -> String {
        self.pin.registration_ref()
    }
    /// Immutable host observation, not a credential or dispatch grant.
    pub fn observation_pin(&self) -> Pin {
        self.pin.clone()
    }
    /// Inspect declared settings from the exact selected workspace/profile.
    /// No effective setting, entitlement or native process is inferred.
    pub fn inspect_declared(
        &mut self,
        managed: Option<&Path>,
        mut clock: impl FnMut() -> Result<u64, Error>,
    ) -> Result<config_review::Inventory, Error> {
        self.revalidate(&mut clock)?;
        let profile = self.profiles.select(self.account())?;
        let workspace = canonical(self.pin.verified().target.workspace(), false)?;
        if overlap(&profile.home, &workspace) || overlap(self.journal.root(), &workspace) {
            return Err(Error::Path);
        }
        let managed = managed.map(|path| canonical(path, false)).transpose()?;
        if managed.as_ref().is_some_and(|path| {
            overlap(path, &profile.home)
                || overlap(path, self.journal.root())
                || overlap(path, &workspace)
        }) {
            return Err(Error::Path);
        }
        let roots = config_review::Roots::new(&profile.config, &workspace, managed.as_deref())
            .map_err(Error::Config)?;
        let inventory = config_review::Inventory::scan(&roots).map_err(Error::Config)?;
        self.revalidate(&mut clock)?;
        inventory.recheck().map_err(Error::Config)?;
        self.revalidate(&mut clock)?;
        Ok(inventory)
    }
    /// Configure the durable reservation before constructing the dispatcher.
    /// The host must already have checked the canonical F01 session.
    pub fn bind_local_session(
        &mut self,
        session: ai_domain::SessionId,
        epoch: EpochId,
    ) -> Result<(), Error> {
        #[cfg(windows)]
        fixed_fence::check_idle(self.journal.root())?;
        let account = self.account().clone();
        let scope = self.scope().clone();
        self.journal
            .bind_local_session(
                journal::LocalSession {
                    session,
                    account_epoch: 1,
                },
                epoch,
                account,
                scope,
            )
            .map_err(|_| Error::Uncertain)
    }
    /// Recheck the exact selected generation after external async work.
    /// Does not renew a lease or expose the authority. Any mismatch denies.
    pub fn revalidate(
        &mut self,
        mut clock: impl FnMut() -> Result<u64, Error>,
    ) -> Result<u64, Error> {
        let before = clock()?;
        if before < self.now {
            return Err(Error::Clock);
        }
        let key = self.account().clone();
        let scope = self.scope().clone();
        let live = self.authority.current(&key, &scope)?;
        let now = clock()?;
        if now < before {
            return Err(Error::Clock);
        }
        self.pin.matches(&live, now)?;
        Prepared::verify(self.pin.verified(), &self.profiles, now)?;
        available(&self.journal)?;
        let root = self.journal.root();
        if checked_file(root, &root.join(STAGING))?
            || checked_file(root, &root.join(EXTERNAL))?
            || read_catalog(root)?.as_deref().map(fingerprint) != self.committed
        {
            return Err(Error::Uncertain);
        }
        self.journal.check_root().map_err(|_| Error::Uncertain)?;
        self.now = now;
        Ok(now)
    }
    pub fn into_dispatcher<P: Platform>(
        self,
        platform: P,
        observer: Box<dyn config_review::Observer>,
        epoch: EpochId,
    ) -> Result<NativeDispatcher<P, A>, dispatch::Error> {
        #[cfg(windows)]
        fixed_fence::check_idle(self.journal.root()).map_err(|error| match error {
            Error::Busy => dispatch::Error::Busy,
            _ => dispatch::Error::Evidence,
        })?;
        let now = platform.now_ms();
        if now < self.now {
            return Err(dispatch::Error::Account(authorization::Error::Clock));
        }
        NativeDispatcher::native(
            platform,
            self.profiles,
            observer,
            self.authority,
            self.pin,
            epoch,
            now,
            self.journal,
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    fn root() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        d
    }
    fn owner() -> OwnerId {
        OwnerId::parse("owner").unwrap()
    }
    fn key(account: &str) -> AccountKey {
        AccountKey {
            owner: owner(),
            provider: ProviderId::parse("claude").unwrap(),
            account: AccountId::parse(account).unwrap(),
        }
    }
    fn profile(root: &Path, account: &str) -> Profile {
        let home = root.join(account);
        let config = home.join("config");
        let temp = home.join("temp");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&temp).unwrap();
        Profile::new(key(account), &home, &config, &temp).unwrap()
    }
    #[test]
    #[cfg(target_os="linux")]
    fn auth_cwd_is_private_home_and_chat_requires_workspace(){
        use std::os::unix::fs::PermissionsExt;
        use super::super::external::Mode;
        let d=root();
        let base=fs::canonicalize(d.path()).unwrap();
        let state=base.join("state");
        let workspace=base.join("workspace");
        for path in [&state,&workspace]{fs::create_dir(path).unwrap();fs::set_permissions(path,fs::Permissions::from_mode(0o700)).unwrap();}
        let exe=base.join("claude");
        fs::write(&exe,b"fixture").unwrap();fs::set_permissions(&exe,fs::Permissions::from_mode(0o700)).unwrap();
        let mut c=Catalog::open(Journal::open(&state).unwrap(),owner()).unwrap();
        let p=profile(&base,"first");
        for path in [base.join("first"),base.join("first/config"),base.join("first/temp")]{
            fs::set_permissions(path,fs::Permissions::from_mode(0o700)).unwrap();
        }
        c.register(p).unwrap();
        for mode in [Mode::AuthStatus,Mode::AuthLogin,Mode::AuthLogout]{
            for scope in [None,Some(workspace.as_path())]{
                let preview=c.external_launch_preview_scoped(&key("first"),&exe,scope,mode).unwrap();
                let command=preview.foreground_command(&preview.sha256_hex()).unwrap();
                assert_eq!(command.get_current_dir(),Some(base.join("first").as_path()));
            }
        }
        for mode in [Mode::Open,Mode::ResumePicker]{
            assert!(c.external_launch_preview_scoped(&key("first"),&exe,None,mode).is_err());
            let preview=c.external_launch_preview_scoped(&key("first"),&exe,Some(&workspace),mode).unwrap();
            assert_eq!(preview.foreground_command(&preview.sha256_hex()).unwrap().get_current_dir(),Some(workspace.as_path()));
        }
    }
    #[test]
    fn register_reopen_remove_without_deleting_native_files() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        c.register(profile(&root, "second")).unwrap();
        assert_eq!(c.accounts().unwrap(), vec![key("first"), key("second")]);
        assert!(Journal::open(&root).is_err());
        drop(c);
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.remove(&key("first")).unwrap();
        assert_eq!(c.remove(&key("first")), Err(Error::Missing));
        drop(c);
        let c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        assert_eq!(c.accounts().unwrap(), vec![key("second")]);
        assert!(root.join("first/config").is_dir());
    }
    #[cfg(target_os="linux")]
    #[test]
    fn external_preparation_retains_exact_catalog_lease_without_spawning(){
        use std::os::unix::fs::PermissionsExt;
        use super::super::external::{Mode,PreparedRun};
        let d=root();
        let base=fs::canonicalize(d.path()).unwrap();
        let binary_dir=root();
        let binary=fs::canonicalize(binary_dir.path()).unwrap().join("claude-fixture");
        fs::write(&binary,b"fixture").unwrap();
        fs::set_permissions(&binary,fs::Permissions::from_mode(0o700)).unwrap();
        let workspace_dir=root();
        let workspace=fs::canonicalize(workspace_dir.path()).unwrap();
        let mut catalog=Catalog::open(Journal::open(&base).unwrap(),owner()).unwrap();
        catalog.register(profile(&base,"first")).unwrap();
        for path in [base.join("first"),base.join("first/config"),base.join("first/temp")]{
            fs::set_permissions(path,fs::Permissions::from_mode(0o700)).unwrap();
        }
        let prepared=PreparedRun::new(catalog,key("first"),&binary,&workspace,Mode::AuthLogin).unwrap();
        assert_eq!(prepared.mode(),Mode::AuthLogin);
        assert_eq!(prepared.sha256_hex().len(),64);
        assert!(Journal::open(&base).is_err());
        assert!(!base.join(EXTERNAL).exists());
        drop(prepared);
        let catalog=Catalog::open(Journal::open(&base).unwrap(),owner()).unwrap();
        assert_eq!(catalog.accounts().unwrap(),vec![key("first")]);
    }
    #[cfg(target_os="linux")]
    #[test]
    fn retained_external_fence_permits_only_native_profile_inspection(){
        use std::os::unix::fs::PermissionsExt;
        let d=root();
        let base=fs::canonicalize(d.path()).unwrap();
        let mut catalog=Catalog::open(Journal::open(&base).unwrap(),owner()).unwrap();
        for id in ["first","second"]{
            catalog.register(profile(&base,id)).unwrap();
            for path in [base.join(id),base.join(id).join("config"),base.join(id).join("temp")]{
                fs::set_permissions(path,fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        catalog.begin_external_run(&key("first")).unwrap();
        assert!(catalog.status().is_err());
        drop(catalog);
        let recovery=ExternalRecovery::inspect(Journal::open_existing(&base).unwrap(),owner()).unwrap();
        let rows=recovery.profile_status().unwrap();
        assert_eq!(rows.len(),2);
        assert!(rows.iter().all(|(p,private)|p.paths_available&&*private));
        assert!(base.join(EXTERNAL).exists());
        assert!(Journal::open_existing(&base).is_err());
        drop(recovery);
        assert!(Catalog::open(Journal::open_existing(&base).unwrap(),owner()).is_err());
    }
    #[test]
    fn foreign_owner_and_duplicate_profiles_are_rejected() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        let p = profile(&root, "first");
        c.register(p.clone()).unwrap();
        assert_eq!(c.register(p), Err(Error::Native(NativeError::Account)));
        let mut foreign = key("first");
        foreign.owner = OwnerId::parse("foreign").unwrap();
        assert_eq!(c.remove(&foreign), Err(Error::Identity));
        drop(c);
        assert!(matches!(
            Catalog::open(Journal::open(&root).unwrap(), foreign.owner),
            Err(Error::Identity)
        ));
    }
    #[test]
    fn leftover_staging_never_replaces_catalog() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        drop(c);
        let before = fs::read(root.join(NAME)).unwrap();
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(root.join(STAGING))
            .unwrap()
            .write_all(b"partial")
            .unwrap();
        assert!(matches!(
            Catalog::open(Journal::open(&root).unwrap(), owner()),
            Err(Error::Uncertain)
        ));
        assert_eq!(fs::read(root.join(NAME)).unwrap(), before);
    }
    #[test]
    fn malformed_catalog_is_not_replaced_with_empty() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(root.join(NAME)).unwrap().write_all(b"{").unwrap();
        assert!(matches!(
            Catalog::open(Journal::open(&root).unwrap(), owner()),
            Err(Error::Corrupt)
        ));
        assert_eq!(fs::read(root.join(NAME)).unwrap(), b"{");
    }

    fn observed(root: &Path) -> authorization::AccountObservation {
        use super::super::super::{Target, Verified};
        use crate::{AccountSnapshot, AccountState, Billing};
        use ai_domain::{ConversationId, EvidenceId, WorkspaceId};
        let exe = root.join("claude.exe");
        fs::write(&exe, b"not executed fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let evidence = |s: &str| EvidenceId::parse(s).unwrap();
        let scope = Scope {
            owner: owner(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("conversation").unwrap(),
        };
        let target = Target::new(
            exe.clone(),
            workspace,
            "fixture".into(),
            super::super::binary_sha256(&exe).unwrap(),
            [2; 32],
        )
        .unwrap();
        let verified = Verified {
            target,
            account: AccountSnapshot {
                key: key("first"),
                scope,
                state: AccountState::Active,
                billing: Billing::Subscription,
                valid_until_ms: 100,
            },
            official_binary: evidence("binary"),
            permitted_interactive_use: evidence("terms"),
            subscription_no_extra_charge: evidence("billing"),
            effective_config_review: evidence("config"),
            workspace_review: evidence("workspace-review"),
            observed_at_ms: 1,
            valid_until_ms: 80,
        };
        authorization::AccountObservation {
            verified,
            generation: 1,
            login_binding: evidence("login"),
            isolation_evidence: evidence("isolation"),
            login: authorization::NativeLogin::OfficialIsolated,
            charge: authorization::Charge::VerifiedNoExtraCharge,
            observed_at_ms: 1,
            valid_until_ms: 80,
        }
    }
    struct Source {
        observation: authorization::AccountObservation,
        calls: usize,
        drift: bool,
    }
    impl Authority for Source {
        fn current(
            &mut self,
            _: &AccountKey,
            _: &Scope,
        ) -> Result<authorization::AccountObservation, authorization::Error> {
            self.calls += 1;
            let mut v = self.observation.clone();
            if self.drift && self.calls > 1 {
                v.generation += 1;
            }
            Ok(v)
        }
    }
    #[test]
    fn exact_selection_retains_lease_and_rechecks_authorization() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        let v = observed(&root);
        let scope = v.verified.account.scope.clone();
        let selected = c
            .select(
                &key("first"),
                &scope,
                Source {
                    observation: v,
                    calls: 0,
                    drift: false,
                },
                || Ok(2),
            )
            .unwrap();
        assert_eq!(selected.account(), &key("first"));
        assert_eq!(selected.authority.calls, 2);
        assert!(Journal::open(&root).is_err());
        drop(selected);
        assert!(Journal::open(&root).is_ok());
    }
    #[test]
    fn registration_ref_is_generation_bound_and_revalidation_detects_catalog_drift() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        let v = observed(&root);
        let scope = v.verified.account.scope.clone();
        let pin = Pin::new(v.clone(), 2).unwrap();
        let mut next = v.clone();
        next.generation += 1;
        assert_ne!(
            pin.native_account_proof().unwrap(),
            Pin::new(next.clone(), 2)
                .unwrap()
                .native_account_proof()
                .unwrap()
        );
        assert_ne!(
            pin.registration_ref(),
            Pin::new(next, 2).unwrap().registration_ref()
        );
        let mut next = v.clone();
        next.login_binding = ai_domain::EvidenceId::parse("different-login").unwrap();
        assert_ne!(
            pin.native_account_proof().unwrap(),
            Pin::new(next.clone(), 2)
                .unwrap()
                .native_account_proof()
                .unwrap()
        );
        assert_ne!(
            pin.registration_ref(),
            Pin::new(next, 2).unwrap().registration_ref()
        );
        let mut selected = c
            .select(
                &key("first"),
                &scope,
                Source {
                    observation: v,
                    calls: 0,
                    drift: false,
                },
                || Ok(2),
            )
            .unwrap();
        assert_eq!(selected.registration_ref(), pin.registration_ref());
        assert_eq!(selected.revalidate(|| Ok(3)), Ok(3));
        assert_eq!(selected.revalidate(|| Ok(2)), Err(Error::Clock));
        let mut bytes = fs::read(root.join(NAME)).unwrap();
        bytes.push(b' ');
        fs::write(root.join(NAME), bytes).unwrap();
        assert_eq!(selected.revalidate(|| Ok(4)), Err(Error::Uncertain));
    }
    #[test]
    fn selection_refuses_authorization_drift_and_extra_charge() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        let mut v = observed(&root);
        let scope = v.verified.account.scope.clone();
        assert!(matches!(
            c.select(
                &key("first"),
                &scope,
                Source {
                    observation: v.clone(),
                    calls: 0,
                    drift: true
                },
                || Ok(2)
            ),
            Err(Error::Authorization(authorization::Error::Identity))
        ));
        let c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        v.charge = authorization::Charge::AdditionalCharge;
        assert!(matches!(
            c.select(
                &key("first"),
                &scope,
                Source {
                    observation: v,
                    calls: 0,
                    drift: false
                },
                || Ok(2)
            ),
            Err(Error::Authorization(authorization::Error::Billing))
        ));
    }
    #[test]
    fn changed_committed_metadata_cannot_be_overwritten() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        let mut changed = fs::read(root.join(NAME)).unwrap();
        changed.push(b' ');
        fs::write(root.join(NAME), &changed).unwrap();
        assert_eq!(c.remove(&key("first")), Err(Error::Uncertain));
        assert_eq!(fs::read(root.join(NAME)).unwrap(), changed);
    }
    #[test]
    fn pending_session_blocks_catalog_and_ancestor_profile_is_rejected() {
        use super::super::super::{AttemptId, Review};
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let config = root.join("config");
        let temp = root.join("temp");
        fs::create_dir(&config).unwrap();
        fs::create_dir(&temp).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        assert_eq!(
            c.register(Profile::new(key("first"), &root, &config, &temp).unwrap()),
            Err(Error::Path)
        );
        drop(c);
        let mut journal = Journal::open(&root).unwrap();
        let review = Review {
            epoch: EpochId::parse("epoch").unwrap(),
            attempt: AttemptId::parse("attempt").unwrap(),
            serial: 1,
            verified: observed(&root).verified,
            expires_at_ms: 20,
        };
        journal.reserve(&review).unwrap();
        drop(journal);
        assert!(matches!(
            Catalog::open(Journal::open(&root).unwrap(), owner()),
            Err(Error::Busy)
        ));
    }

    fn interrupted(root: &Path, bytes: &[u8]) {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(root.join(STAGING))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
    #[test]
    fn discard_exact_interrupted_stage_preserves_committed_profiles() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        drop(c);
        let committed = fs::read(root.join(NAME)).unwrap();
        interrupted(&root, b"{");
        let recovery = StagingRecovery::inspect(Journal::open(&root).unwrap(), owner()).unwrap();
        let review = recovery.review().clone();
        assert_eq!(review.staged_bytes, 1);
        assert_eq!(review.committed_profiles, 1);
        assert!(Journal::open(&root).is_err());
        let c = recovery.discard(&review.token).unwrap();
        assert_eq!(c.accounts().unwrap(), vec![key("first")]);
        assert_eq!(fs::read(root.join(NAME)).unwrap(), committed);
        assert!(!root.join(STAGING).exists());
    }
    #[test]
    fn discard_never_promotes_stage_on_first_write() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        interrupted(&root, b"");
        let recovery = StagingRecovery::inspect(Journal::open(&root).unwrap(), owner()).unwrap();
        assert!(!recovery.review().committed_exists);
        let token = recovery.review().token.clone();
        let c = recovery.discard(&token).unwrap();
        assert!(c.accounts().unwrap().is_empty());
        assert!(!root.join(NAME).exists());
    }
    #[test]
    fn stale_confirmation_and_stage_replacement_are_rejected() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        interrupted(&root, b"first");
        let recovery = StagingRecovery::inspect(Journal::open(&root).unwrap(), owner()).unwrap();
        let token = recovery.review().token.clone();
        assert!(matches!(recovery.discard("wrong"), Err(Error::Identity)));
        let recovery = StagingRecovery::inspect(Journal::open(&root).unwrap(), owner()).unwrap();
        fs::write(root.join(STAGING), b"second").unwrap();
        assert!(matches!(recovery.discard(&token), Err(Error::Uncertain)));
        assert_eq!(fs::read(root.join(STAGING)).unwrap(), b"second");
    }
    #[test]
    fn corrupt_committed_catalog_cannot_be_repaired_by_discard() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        drop(c);
        fs::write(root.join(NAME), b"{").unwrap();
        interrupted(&root, b"stage");
        assert!(matches!(
            StagingRecovery::inspect(Journal::open(&root).unwrap(), owner()),
            Err(Error::Corrupt)
        ));
        assert_eq!(fs::read(root.join(STAGING)).unwrap(), b"stage");
    }

    #[test]
    fn unavailable_profile_can_be_listed_and_forgotten_but_not_selected() {
        let d = root();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        c.register(profile(&root, "first")).unwrap();
        c.register(profile(&root, "second")).unwrap();
        drop(c);
        fs::remove_dir(root.join("first/config")).unwrap();
        let mut c = Catalog::open(Journal::open(&root).unwrap(), owner()).unwrap();
        assert_eq!(
            c.status().unwrap(),
            vec![
                ProfileStatus {
                    account: key("first"),
                    paths_available: false
                },
                ProfileStatus {
                    account: key("second"),
                    paths_available: true
                },
            ]
        );
        assert!(c.profiles.select(&key("first")).is_err());
        assert!(c.profiles.select(&key("second")).is_ok());
        c.remove(&key("first")).unwrap();
        assert_eq!(c.accounts().unwrap(), vec![key("second")]);
        assert!(root.join("first/temp").is_dir());
    }
}
