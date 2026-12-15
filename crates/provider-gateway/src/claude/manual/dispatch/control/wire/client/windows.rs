//! Native Windows named-pipe client for a trusted local human UI. The
//! launcher/provisioner owns secure pipe creation and peer-token checks.
//! This adapter never opens an arbitrary path or inherits an unverified pipe.
use super::{Client,ConnectionBinding,Operation,Snapshot,MAX_FRAME};
use crate::claude::manual::{ProcessRef,os_identity::WindowsRetained,
    native::catalog::windows::{acl,pipe_peer,principal::{Principal as NativePrincipal,PeerPin},secure_pipe::{PipeName,INSTANCE_LIMIT}}};
use std::time::Duration;
use tokio::{io::{AsyncReadExt,AsyncWriteExt},net::windows::named_pipe::{ClientOptions,NamedPipeClient,PipeEnd,PipeMode},time::timeout};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Security,Shape,Peer,Io,Timeout,Protocol(super::Error)}
/// Must query actual server PID/token SID, local endpoint and protected DACL
/// against trusted launcher identity. No wire field or name-only proof.
pub trait Security{
    fn verify_server(&mut self,pipe:&NamedPipeClient,daemon:&ProcessRef)->Result<(),Error>;
}
/// Concrete client-side verifier for a separately trusted daemon process
/// and exact executable path. The endpoint independently checks native
/// DACL, pipe IDs, owner and token generation before/after each exchange.
/// This does not establish a publisher signature or loaded-image hash.
pub struct PinnedDaemon{
    process:WindowsRetained,executable:std::path::PathBuf,native:NativePrincipal,token:PeerPin,
}
impl PinnedDaemon{
    pub fn new(daemon:&ProcessRef,executable:std::path::PathBuf)->Result<Self,Error>{
        let native=NativePrincipal::current().map_err(|_|Error::Security)?;
        let process=WindowsRetained::open(daemon,Some(&executable)).map_err(|_|Error::Peer)?;
        let token=native.pin_process(daemon).map_err(|_|Error::Security)?;
        process.require_alive(Some(&executable)).map_err(|_|Error::Peer)?;
        Ok(Self{process,executable,native,token})
    }
}
impl Security for PinnedDaemon{
    fn verify_server(&mut self,pipe:&NamedPipeClient,daemon:&ProcessRef)->Result<(),Error>{
        if self.process.process()!=daemon{return Err(Error::Security);}
        self.process.require_alive(Some(&self.executable)).map_err(|_|Error::Peer)?;
        acl::check_pipe(&self.native,pipe).map_err(|_|Error::Security)?;
        pipe_peer::verify(pipe,false,&self.native,daemon).map_err(|_|Error::Security)?;
        self.native.recheck_peer(&self.token).map_err(|_|Error::Security)?;
        self.process.require_alive(Some(&self.executable)).map_err(|_|Error::Peer)
    }
}
pub struct Session<B:Security>{pipe:NamedPipeClient,client:Client,daemon:WindowsRetained,security:B,
    native:NativePrincipal,token:PeerPin}
impl<B:Security> Session<B>{
    /// Move this authenticated transport into the local desktop lifecycle.
    pub fn into_desktop(self)->super::desktop::Desktop<Self>{super::desktop::Desktop::new(self)}
    fn verify(&mut self)->Result<(),Error>{
        let info=self.pipe.info().map_err(|_|Error::Io)?;
        if !matches!(info.end,PipeEnd::Client)||!matches!(info.mode,PipeMode::Byte)||info.max_instances!=u32::from(INSTANCE_LIMIT){
            return Err(Error::Shape);
        }
        self.daemon.require_alive(None).map_err(|_|Error::Peer)?;
        acl::check_pipe(&self.native,&self.pipe).map_err(|_|Error::Security)?;
        pipe_peer::verify(&self.pipe,false,&self.native,self.daemon.process()).map_err(|_|Error::Security)?;
        self.security.verify_server(&self.pipe,self.daemon.process())?;
        pipe_peer::verify(&self.pipe,false,&self.native,self.daemon.process()).map_err(|_|Error::Security)?;
        acl::check_pipe(&self.native,&self.pipe).map_err(|_|Error::Security)?;
        if self.native.owner()!=self.client.binding().owner(){return Err(Error::Security);}
        self.native.recheck_peer(&self.token).map_err(|_|Error::Security)?;
        self.daemon.require_alive(None).map_err(|_|Error::Peer)
    }
    /// Connect exactly once to the rendezvous name supplied by the trusted
    /// launcher. No arbitrary pipe path, wait/retry, or elevation.
    pub fn connect(name:&PipeName,daemon:ProcessRef,security:B,binding:ConnectionBinding)->Result<Self,Error>{
        let native=NativePrincipal::current().map_err(|_|Error::Security)?;
        if native.owner()!=binding.owner(){return Err(Error::Security);}
        native.verify_process(&daemon).map_err(|_|Error::Security)?;
        // SECURITY_IDENTIFICATION, never delegation/impersonation privileges.
        let pipe=ClientOptions::new().pipe_mode(PipeMode::Byte)
            .security_qos_flags(0x0001_0000).open(name.as_str()).map_err(|_|Error::Io)?;
        Self::from_open_pipe(pipe,daemon,security,binding)
    }
    /// Private: only the typed local rendezvous path can open a handle.
    fn from_open_pipe(pipe:NamedPipeClient,daemon:ProcessRef,security:B,binding:ConnectionBinding)->Result<Self,Error>{
        let native=NativePrincipal::current().map_err(|_|Error::Security)?;
        if native.owner()!=binding.owner(){return Err(Error::Security);}
        pipe_peer::verify(&pipe,false,&native,&daemon).map_err(|_|Error::Security)?;
        let daemon=WindowsRetained::open(&daemon,None).map_err(|_|Error::Peer)?;
        let token=native.pin_process(daemon.process()).map_err(|_|Error::Security)?;
        let mut session=Self{pipe,client:Client::new(binding),daemon,security,native,token};
        session.verify()?;Ok(session)
    }
    pub fn snapshot(&self)->Option<&Snapshot>{self.client.snapshot()}
    pub fn binding(&self)->&ConnectionBinding{self.client.binding()}
    pub fn can_request(&self,operation:Operation)->bool{self.client.can_request(operation)}
    /// Consuming exchange closes on cancellation or ambiguity. No replay.
    pub async fn exchange(mut self,operation:Operation)->Result<Self,Error>{
        self.verify()?;
        let request=self.client.request(operation).map_err(Error::Protocol)?;
        let deadline=if matches!(operation,Operation::Open|Operation::Confirm|Operation::Resume){
            Duration::from_secs(30)
        }else{Duration::from_secs(12)};
        let response=timeout(deadline,async{
            self.pipe.write_all(&request).await.map_err(|_|Error::Io)?;
            let mut header=[0u8;4];
            self.pipe.read_exact(&mut header).await.map_err(|_|Error::Io)?;
            let n=u32::from_be_bytes(header) as usize;
            if n==0||n>MAX_FRAME{return Err(Error::Protocol(super::Error::Frame));}
            let mut frame=vec![0;4+n];frame[..4].copy_from_slice(&header);
            self.pipe.read_exact(&mut frame[4..]).await.map_err(|_|Error::Io)?;
            Ok::<_,Error>(frame)
        }).await.map_err(|_|Error::Timeout)??;
        self.verify()?;
        self.client.accept(&response).map_err(Error::Protocol)?;
        Ok(self)
    }
    pub fn disconnect(self){drop(self);}
}

impl<B:Security> super::desktop::Transport for Session<B>{
    type Error=Error;
    fn binding(&self)->&ConnectionBinding{Session::binding(self)}
    fn snapshot(&self)->Option<&Snapshot>{Session::snapshot(self)}
    fn can_request(&self,op:Operation)->bool{Session::can_request(self,op)}
    fn exchange(self,op:Operation)->impl std::future::Future<Output=Result<Self,Self::Error>>{
        Session::exchange(self,op)
    }
}
