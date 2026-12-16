//! Native desktop bridge for one explicitly supplied rendezvous. The
//! launcher owns trust in the daemon process and executable. No discovery,
//! command-line credential, automatic retry or offline fallback.
use ai_ipc::{control::ControlError,product_credentials as wire};
use ai_provider_gateway::claude::manual::{ProcessRef,native::catalog::windows::product_pipe::{self,PipeName}};
use std::{path::PathBuf,sync::atomic::{AtomicBool,Ordering}};

pub struct CatalogueRequest{
    name:PipeName,
    daemon:ProcessRef,
    executable:PathBuf,
    request:wire::Request,
}
impl CatalogueRequest{
    pub fn new(name:PipeName,daemon:ProcessRef,executable:PathBuf,request:wire::Request)->Result<Self,ControlError>{
        wire::validate_request(&request)?;
        if !executable.is_absolute()||daemon.pid==0||daemon.start_identity==0{return Err(ControlError::Identity);}
        Ok(Self{name,daemon,executable,request})
    }
    /// Run on the existing desktop worker, never the UI event loop. The
    /// request is consumed; a fresh launcher rendezvous is required for
    /// every refresh or page. Cancellation discards the completed result.
    pub fn run(self,cancel:&AtomicBool)->Result<wire::Reply,ControlError>{
        if cancel.load(Ordering::Acquire){return Err(ControlError::Unavailable);}
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let reply=runtime.block_on(product_pipe::request(&self.name,&self.daemon,&self.executable,self.request))?;
        if cancel.load(Ordering::Acquire){return Err(ControlError::Unavailable);}
        Ok(reply)
    }
}

/// Explicit desktop launch configuration, supplied by the local operator
/// or trusted distribution, never by a chat/model. Digest and installation
/// identity are distinct; installation is not an API credential.
#[derive(Clone)]
pub(crate) struct Config{
    pub(crate) root:PathBuf,
    daemon:PathBuf,
    digest:[u8;32],
    installation:[u8;32],
}
pub(crate) fn split_args(mut args:Vec<std::ffi::OsString>)->std::io::Result<(Vec<std::ffi::OsString>,Option<Config>)>{
    let matches:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--windows-product-catalogue").then_some(i)).collect();
    if matches.is_empty(){return Ok((args,None));}
    let i=matches[0];
    let invalid=||std::io::Error::new(std::io::ErrorKind::InvalidInput,"--windows-product-catalogue requires instance directory, installed daemon, trusted SHA-256, installation ID and --confirm-independent-backup-boundary-v1");
    if matches.len()!=1||i==0||i.checked_add(6)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,root,daemon,digest,installation,confirm]=tail.as_slice()else{return Err(invalid());};
    if confirm!="--confirm-independent-backup-boundary-v1"{return Err(invalid());}
    let root=PathBuf::from(root);let daemon=PathBuf::from(daemon);
    if !root.is_absolute()||!daemon.is_absolute(){return Err(invalid());}
    let decode=|s:&std::ffi::OsString|->std::io::Result<[u8;32]>{
        let s=s.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).ok_or_else(invalid)?;
        let mut hash=[0;32];for (i,b) in hash.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_|invalid())?;}
        if hash==[0;32]{return Err(invalid());}Ok(hash)
    };
    Ok((args,Some(Config{root,daemon,digest:decode(digest)?,installation:decode(installation)?})))
}
impl Config{
    pub(crate) fn run(&self,request:wire::Request,cancel:&AtomicBool)->Result<wire::Reply,crate::catalog_capture::Failure>{
        use crate::catalog_capture::Failure;
        use ai_provider_gateway::claude::manual::{os_identity,native::catalog::windows::desktop::InstalledDaemon};
        use tokio::{io::AsyncReadExt,time::timeout};
        use std::time::Duration;
        crate::catalog_capture::check(cancel)?;
        wire::validate_request(&request).map_err(|_|Failure::Invalid)?;
        let daemon=InstalledDaemon::open(&self.daemon,self.digest).map_err(|_|Failure::UnsafeFile)?;
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
        let result=runtime.block_on(async{
            let mut child=daemon.start_catalogue_child(&self.root,self.installation,true).map_err(|_|Failure::Io)?;
            let pid=child.id().ok_or(Failure::Invalid)?;
            // Process identity comes from the child we just launched,
            // not from the untrusted rendezvous bytes.
            let expected=os_identity::sample_executable(pid,daemon.path()).map_err(|_|Failure::Invalid)?.process;
            let mut stdout=child.stdout.take().ok_or(Failure::Io)?;
            let result=async{
                let name=timeout(Duration::from_secs(30),async{
                    let mut header=[0;4];stdout.read_exact(&mut header).await.map_err(|_|Failure::Io)?;
                    let len=u32::from_be_bytes(header) as usize;
                    if len==0||len>128{return Err(Failure::Limit);}
                    let mut bytes=vec![0;len];stdout.read_exact(&mut bytes).await.map_err(|_|Failure::Io)?;
                    let name=std::str::from_utf8(&bytes).map_err(|_|Failure::Invalid)?;
                    PipeName::parse(name).map_err(|_|Failure::Invalid)
                }).await.map_err(|_|Failure::Io)??;
                crate::catalog_capture::check(cancel)?;
                daemon.recheck().map_err(|_|Failure::Changed)?;
                let reply=product_pipe::request(&name,&expected,daemon.path(),request).await.map_err(|_|Failure::Io)?;
                daemon.recheck().map_err(|_|Failure::Changed)?;
                if reply.state==wire::State::Unavailable as i32{return Err(Failure::Invalid);}
                Ok(reply)
            }.await;
            drop(stdout);
            // No kill or replay on ambiguous startup/transfer; allow
            // the one-shot child to drain its bounded listener and exit.
            let exited=timeout(Duration::from_secs(15),child.wait()).await;
            match (result,exited){
                (Ok(reply),Ok(Ok(status))) if status.success()=>Ok(reply),
                (Err(e),_)=>Err(e),
                _=>Err(Failure::Io),
            }
        })?;
        crate::catalog_capture::check(cancel)?;
        Ok(result)
    }
}

impl Config{
    pub(crate) fn installation(&self)->[u8;32]{self.installation}
    pub(crate) fn installed_daemon(&self)->Result<ai_provider_gateway::claude::manual::native::catalog::windows::desktop::InstalledDaemon,crate::catalog_capture::Failure>{
        ai_provider_gateway::claude::manual::native::catalog::windows::desktop::InstalledDaemon::open(&self.daemon,self.digest)
            .map_err(|_|crate::catalog_capture::Failure::UnsafeFile)
    }
}
