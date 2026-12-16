//! One-shot read-only product catalogue over the exact private pipe
//! primitive from #24. A trusted launcher supplies each expected process
//! identity out of band; same-SID discovery alone is not authentication.
use super::{acl,pipe_peer,principal::{Principal,PeerPin},secure_pipe::{SecureListener,SecureServer,INSTANCE_LIMIT}};
pub use super::secure_pipe::PipeName;
use crate::claude::manual::{ProcessRef,os_identity::WindowsRetained};
use ai_ipc::{control::{self,ControlError},product_credentials as wire};
use std::{future::Future,path::{Path,PathBuf},os::windows::io::{AsHandle,AsRawHandle},time::{Duration,Instant}};
use tokio::{io::{AsyncReadExt,AsyncWriteExt},net::windows::named_pipe::{ClientOptions,NamedPipeClient,PipeEnd,PipeMode},time::timeout};

const DEADLINE:Duration=Duration::from_secs(12);
const RECEIVED:u8=0xA5;

struct PinnedPeer{
    local:Principal,
    peer:WindowsRetained,
    token:PeerPin,
    executable:PathBuf,
}
impl PinnedPeer{
    fn new(expected:&ProcessRef,executable:&Path)->Result<Self,ControlError>{
        if expected.pid==std::process::id(){return Err(ControlError::Identity);}
        let executable=super::super::canonical(executable,true).map_err(|_|ControlError::Path)?;
        let local=Principal::current().map_err(|_|ControlError::Identity)?;
        let peer=WindowsRetained::open(expected,Some(&executable)).map_err(|_|ControlError::Identity)?;
        let token=local.pin_process(expected).map_err(|_|ControlError::Identity)?;
        let this=Self{local,peer,token,executable};
        this.recheck()?;
        Ok(this)
    }
    fn recheck(&self)->Result<(),ControlError>{
        self.local.recheck_peer(&self.token).map_err(|_|ControlError::Identity)?;
        self.peer.require_alive(Some(&self.executable)).map_err(|_|ControlError::Identity)
    }
    fn verify<H:AsHandle+AsRawHandle>(&self,pipe:&H,server:bool)->Result<(),ControlError>{
        self.recheck()?;
        acl::check_pipe(&self.local,pipe).map_err(|_|ControlError::Identity)?;
        pipe_peer::verify(pipe,server,&self.local,self.peer.process()).map_err(|_|ControlError::Identity)?;
        self.recheck()
    }
}
/// Expiring, single-use listener. First-instance creation and protected
/// owner/SYSTEM DACL occur atomically, before publishing its name.
pub struct CatalogueListener{
    listener:SecureListener,
    peer:PinnedPeer,
    created:Instant,
}
impl CatalogueListener{
    pub fn bind(expected_ui:&ProcessRef,executable:&Path)->Result<Self,ControlError>{
        let peer=PinnedPeer::new(expected_ui,executable)?;
        let listener=SecureListener::bind(&peer.local).map_err(|_|ControlError::Path)?;
        peer.recheck()?;
        Ok(Self{listener,peer,created:Instant::now()})
    }
    pub fn name(&self)->&PipeName{self.listener.name()}
    pub fn owner(&self)->&ai_domain::OwnerId{self.peer.local.owner()}
    /// Consume on success, error or cancellation. No automatic reconnect.
    pub async fn serve<F,Fut>(self,dispatch:F)->Result<(),ControlError>
    where F:FnOnce(wire::Request)->Fut,Fut:Future<Output=wire::Reply>{
        let remaining=DEADLINE.checked_sub(self.created.elapsed()).ok_or(ControlError::Timeout)?;
        let Self{listener,peer,..}=self;
        timeout(remaining,async move{
            let mut pipe:SecureServer=listener.accept().await.map_err(|_|ControlError::Io(std::io::Error::other("pipe accept")))?;
            // interprocess allocates a spare on accept: remove it before
            // any request is admitted.
            drop(listener);
            peer.verify(&pipe,true)?;
            let request:wire::Request=control::receive(&mut pipe).await?;
            wire::validate_request(&request)?;
            peer.verify(&pipe,true)?;
            let reply=dispatch(request.clone()).await;
            wire::validate_reply(&request,&reply)?;
            peer.verify(&pipe,true)?;
            control::send(&mut pipe,&reply).await?;
            // Wait for bounded client receipt; server drop never flushes
            // unread data or waits indefinitely. No more request frames.
            let mut ack=[0u8;1];
            pipe.read_exact(&mut ack).await?;
            if ack!=[RECEIVED]{return Err(ControlError::Invalid);}
            Ok(())
        }).await.map_err(|_|ControlError::Timeout)?
    }
}
fn verify_client(peer:&PinnedPeer,pipe:&NamedPipeClient)->Result<(),ControlError>{
    let info=pipe.info()?;
    if !matches!(info.end,PipeEnd::Client)||!matches!(info.mode,PipeMode::Byte)||info.max_instances!=u32::from(INSTANCE_LIMIT){
        return Err(ControlError::Identity);
    }
    peer.verify(pipe,false)
}
/// The name and process reference are supplied by the trusted launcher,
/// not a discovery scan, UI text input or fields of the received message.
pub async fn request(name:&PipeName,expected_daemon:&ProcessRef,executable:&Path,request:wire::Request)->Result<wire::Reply,ControlError>{
    wire::validate_request(&request)?;
    let peer=PinnedPeer::new(expected_daemon,executable)?;
    timeout(DEADLINE,async{
        let mut pipe=ClientOptions::new().pipe_mode(PipeMode::Byte)
            .security_qos_flags(0x0001_0000).open(name.as_str())?;
        verify_client(&peer,&pipe)?;
        control::send(&mut pipe,&request).await?;
        let reply:wire::Reply=control::receive(&mut pipe).await?;
        wire::validate_reply(&request,&reply)?;
        verify_client(&peer,&pipe)?;
        pipe.write_all(&[RECEIVED]).await?;
        Ok(reply)
    }).await.map_err(|_|ControlError::Timeout)?
}
