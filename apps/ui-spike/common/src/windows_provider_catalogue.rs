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
