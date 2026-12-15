//! Shared local Windows foreground entry for workbench integration.
//! Call from a dedicated local worker, not UI rendering, remote RPC,
//! tools, model dispatch or background scheduling.
use ai_provider_gateway::{AccountId,claude::manual::native::catalog::{
    Error as CatalogError,windows::{LocalCatalog,Runtime,local_access::system_root},
}};
pub use ai_provider_gateway::claude::manual::native::catalog::windows::{
    Mode,desktop::{ConsoleRequest,ConsoleProcess,ConsoleState,InstalledDaemon,REVIEW_TTL},
};
pub use ai_provider_gateway::claude::manual::native::status::{Report,Login,Plan,MAX_REPORT_BYTES};
use std::{path::{Path,PathBuf,Component,Prefix},os::windows::fs::MetadataExt};
#[derive(Debug)]
pub enum Error{Path,Catalog(CatalogError),MissingFence}
impl From<CatalogError> for Error{fn from(e:CatalogError)->Self{Self::Catalog(e)}}
/// Verify supplied spelling before canonicalization so junctions cannot
/// be hidden at the desktop/CLI boundary.
pub fn local_path(path:&Path)->Result<PathBuf,Error>{
    let mut parts=path.components();
    if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))||
        !matches!(parts.next(),Some(Component::RootDir))||
        parts.any(|c|!matches!(c,Component::Normal(_))){return Err(Error::Path);}
    for ancestor in path.ancestors(){
        if !ancestor.is_absolute(){continue;}
        let meta=std::fs::symlink_metadata(ancestor).map_err(|_|Error::Path)?;
        if meta.file_type().is_symlink()||meta.file_attributes()&0x400!=0{return Err(Error::Path);}
    }
    std::fs::canonicalize(path).map_err(|_|Error::Path)
}
/// Read-only inventory of local profile metadata. Authentication, quota
/// and provider account registration are separate product contracts.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProfileRow{pub account:String,pub paths_available:bool}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Inventory{pub profiles:Vec<ProfileRow>,pub fixed_fence_ready:bool}
pub struct Panel{root:PathBuf}
impl Panel{
    pub fn new(root:&Path)->Result<Self,Error>{Ok(Self{root:local_path(root)?})}
    fn with_catalog<T>(&self,apply:impl FnOnce(&mut LocalCatalog)->Result<T,Error>)
        ->Result<T,Error>{
        let mut catalog=LocalCatalog::inspect(&self.root)?;
        apply(&mut catalog)
    }
    /// Busy/recovery errors are returned rather than fabricated accounts.
    pub async fn inventory(&self)->Result<Inventory,Error>{
        self.with_catalog(|catalog|{
            let profiles=catalog.status()?.into_iter().map(|row|ProfileRow{
                account:row.account.account.as_str().to_owned(),paths_available:row.paths_available,
            }).collect();
            Ok(Inventory{profiles,fixed_fence_ready:catalog.fixed_fence_ready()?})
        })
    }
    /// Explicit local import of an official diagnostic, not terminal
    /// scraping or a credential query. Caller owns the raw buffer and
    /// should discard it immediately; the projection holds no identity.
    pub async fn diagnostic(&self,account:AccountId,raw:&[u8],exit:i32)->Result<Report,Error>{
        if raw.is_empty()||raw.len()>MAX_REPORT_BYTES{return Err(CatalogError::Corrupt.into());}
        self.with_catalog(|catalog|Ok(catalog.auth_report(account,raw,exit)?))
    }
    /// Returns only a reviewed, expiring, single-use console handoff.
    /// The native catalogue lease is released before the desktop may
    /// show it, and the new console must obtain its own fresh exact review.
    pub async fn prepare(&self,account:AccountId,exe:&Path,workspace:&Path,mode:Mode)
        ->Result<ConsoleRequest,Error>{
        let exe=local_path(exe)?;
        let workspace=local_path(workspace)?;
        self.with_catalog(|catalog|{
            if !catalog.fixed_fence_ready()?{return Err(Error::MissingFence);}
            let review=catalog.preview(account,&exe,&workspace,mode,
                Runtime{system_root:system_root()?,git_bash:None})?;
            Ok(ConsoleRequest::new(&self.root,review)?)
        })
    }
}
