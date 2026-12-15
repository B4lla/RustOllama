//! Native Windows byte-mode named pipe transport. No default DACL or
//! remote/TCP fallback. Only a trusted OS provisioner may supply handles;
//! product activation requires an independent concrete SID/DACL verifier.
use super::{Authority,Error as WorkerError,Host,Principal,Progress,Worker};
use crate::claude::manual::{ProcessRef,os_identity::WindowsRetained,
    native::catalog::windows::{acl,pipe_peer,principal::{Principal as NativePrincipal,PeerPin}}};
use std::{future::Future,io::{self,Read,Write},task::{Context,Poll,Waker}};
use tokio::net::windows::named_pipe::{NamedPipeServer,PipeEnd,PipeMode};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Security,Shape,Io,Busy,Closed,Worker(WorkerError)}
/// The native implementation must establish protected owner-specific DACL,
/// local-only first-instance creation, non-inheritable handles, and actual
/// client SID/session/process identity from the accepted pipe/OS token.
/// No caller-supplied SID, PID, boolean attestation or wire grant suffices.
/// These methods must be bounded and must not expose raw terminal data.
pub trait Security{
    fn verify_listener(&mut self,pipe:&NamedPipeServer)->Result<(),Error>;
    fn admit(&mut self,pipe:&NamedPipeServer)->Result<Principal,Error>;
    fn revalidate(&mut self,pipe:&NamedPipeServer,principal:&Principal)->Result<(),Error>;
    /// Independently supply the expected trusted launcher process identity.
    /// The endpoint also queries the actual pipe PID and session itself;
    /// a PID from wire input or the Principal is never sufficient.
    fn client_process(&mut self,_pipe:&NamedPipeServer,_principal:&Principal)->Result<ProcessRef,Error>{
        Err(Error::Security)
    }
}
/// Actual unbuffered nonblocking pipe adapter, consumed by the shared worker.
/// There is no constructor accepting raw/unverified handles for general use.
pub struct Stream{pipe:NamedPipeServer,client:WindowsRetained,token:PeerPin}
impl Read for Stream{
    fn read(&mut self,out:&mut [u8])->io::Result<usize>{
        self.client.require_alive(None).map_err(|_|io::ErrorKind::PermissionDenied)?;
        match self.pipe.try_read(out){
            Err(e) if e.kind()==io::ErrorKind::BrokenPipe=>Ok(0),
            other=>other,
        }
    }
}
impl Write for Stream{
    fn write(&mut self,bytes:&[u8])->io::Result<usize>{
        self.client.require_alive(None).map_err(|_|io::ErrorKind::PermissionDenied)?;
        self.pipe.try_write(bytes)
    }
    // No user-space buffer and no blocking FlushFileBuffers. Successful
    // write means bytes accepted by transport, not consumed by a client.
    fn flush(&mut self)->io::Result<()>{Ok(())}
}
fn check_shape(pipe:&NamedPipeServer)->Result<(),Error>{
    let info=pipe.info().map_err(|_|Error::Io)?;
    if !matches!(info.end,PipeEnd::Server)||!matches!(info.mode,PipeMode::Byte)||info.max_instances!=1{
        return Err(Error::Shape);
    }
    Ok(())
}
/// One server handle at a time. Rearming is explicit and requires a newly
/// provisioned, independently verified handle; never reconnect an old peer.
pub struct Endpoint<H:Host,A:Authority,B:Security>{
    worker:Worker<H,A,Stream>,waiting:Option<NamedPipeServer>,security:B,closed:bool,
    native:Option<NativePrincipal>,
}
impl<H:Host,A:Authority,B:Security> Endpoint<H,A,B>{
    pub fn new(worker:Worker<H,A,Stream>,security:B)->Self{
        Self{worker,waiting:None,security,closed:false,native:None}
    }
    /// Takes ownership only after the actual security/shape check.
    /// No default ServerOptions::create path is exposed.
    pub fn arm(&mut self,pipe:NamedPipeServer)->Result<(),Error>{
        if self.closed{return Err(Error::Closed);}
        if self.waiting.is_some()||!self.worker.quiescent(){return Err(Error::Busy);}
        let native=NativePrincipal::current().map_err(|_|Error::Security)?;
        if native.owner()!=super::super::current_binding(&self.worker.control).owner(){
            return Err(Error::Security);
        }
        check_shape(&pipe)?;
        acl::check_pipe(&native,&pipe).map_err(|_|Error::Security)?;
        self.security.verify_listener(&pipe)?;
        acl::check_pipe(&native,&pipe).map_err(|_|Error::Security)?;
        native.recheck().map_err(|_|Error::Security)?;
        if let Some(old)=&self.native{old.recheck().map_err(|_|Error::Security)?;}
        self.native=Some(native);
        self.waiting=Some(pipe);Ok(())
    }
    pub fn quiescent(&self)->bool{self.worker.quiescent()}
    pub fn recover(&mut self)->Result<(),Error>{
        if self.waiting.is_some(){return Err(Error::Busy);}
        self.worker.recover().map_err(Error::Worker)
    }
    pub fn shutdown(&mut self)->Result<(),Error>{
        self.closed=true;self.waiting.take();
        self.worker.shutdown().map_err(Error::Worker)
    }
    fn check_peer(&mut self)->Result<(),Error>{
        if self.closed{return Ok(());}
        if let Some(native)=&self.native{native.recheck().map_err(|_|Error::Security)?;}
        let Some(peer)=self.worker.peer.as_ref() else{return Ok(());};
        let native=self.native.as_ref().ok_or(Error::Security)?;
        if native.owner()!=&peer.connection.principal.owner{return Err(Error::Security);}
        let process=peer.stream.client.process();
        peer.stream.client.require_alive(None).map_err(|_|Error::Security)?;
        acl::check_pipe(native,&peer.stream.pipe).map_err(|_|Error::Security)?;
        self.security.revalidate(&peer.stream.pipe,&peer.connection.principal)?;
        if self.security.client_process(&peer.stream.pipe,&peer.connection.principal)?!=*process{
            return Err(Error::Security);
        }
        pipe_peer::verify(&peer.stream.pipe,true,native,process).map_err(|_|Error::Security)?;
        acl::check_pipe(native,&peer.stream.pipe).map_err(|_|Error::Security)?;
        native.recheck_peer(&peer.stream.token).map_err(|_|Error::Security)?;
        peer.stream.client.require_alive(None).map_err(|_|Error::Security)
    }
    /// Trusted in-process events only. No raw terminal byte wire command.
    pub fn local_terminal(&mut self,key:&crate::claude::manual::dispatch::control::SessionKey,
        sequence:u64,action:crate::claude::manual::live_surface::local_panel::LocalAction)
        ->Result<crate::claude::manual::live_surface::local_panel::LocalResult,Error>{
        if self.closed||!self.worker.connected(){return Err(Error::Closed);}
        if let Err(e)=self.check_peer(){self.shutdown()?;return Err(e);}
        let result=self.worker.local_terminal(key,sequence,action).map_err(Error::Worker)?;
        if let Err(e)=self.check_peer(){self.shutdown()?;return Err(e);}
        Ok(result)
    }
    pub fn tick(&mut self)->Result<Progress,Error>{
        // Physical peer security is checked even when idle or no frame
        // arrives; the worker independently checks human authorization.
        let peer_check=self.check_peer();
        if let Err(e)=peer_check{
            let cleanup=self.shutdown();
            let _=self.worker.tick();
            cleanup?;
            return Err(e);
        }
        let progress=self.worker.tick().map_err(Error::Worker)?;
        if self.closed||self.worker.connected()||!self.worker.quiescent(){return Ok(progress);}
        let Some(pipe)=self.waiting.as_ref() else{return Ok(progress);};
        // connect() is cancellation-safe; the outer daemon drives periodic
        // ticks. Poll once without waiting or holding a mutable worker borrow.
        let ready={
            let mut cx=Context::from_waker(Waker::noop());
            let mut future=std::pin::pin!(pipe.connect());
            future.as_mut().poll(&mut cx)
        };
        match ready{
            Poll::Pending=>return Ok(progress),
            Poll::Ready(Err(_))=>{self.waiting.take();return Err(Error::Io);}
            Poll::Ready(Ok(()))=>{}
        }
        let pipe=self.waiting.take().ok_or(Error::Io)?;
        check_shape(&pipe)?;
        self.security.verify_listener(&pipe)?;
        let principal=self.security.admit(&pipe)?;
        let native=self.native.as_ref().ok_or(Error::Security)?;
        acl::check_pipe(native,&pipe).map_err(|_|Error::Security)?;
        if native.owner()!=&principal.owner{return Err(Error::Security);}
        let process=self.security.client_process(&pipe,&principal)?;
        pipe_peer::verify(&pipe,true,native,&process).map_err(|_|Error::Security)?;
        let client=WindowsRetained::open(&process,None).map_err(|_|Error::Security)?;
        self.security.revalidate(&pipe,&principal)?;
        if self.security.client_process(&pipe,&principal)?!=process{return Err(Error::Security);}
        let token=native.pin_process(&process).map_err(|_|Error::Security)?;
        client.require_alive(None).map_err(|_|Error::Security)?;
        self.security.revalidate(&pipe,&principal)?;
        if self.security.client_process(&pipe,&principal)?!=process{return Err(Error::Security);}
        native.recheck_peer(&token).map_err(|_|Error::Security)?;
        pipe_peer::verify(&pipe,true,native,&process).map_err(|_|Error::Security)?;
        acl::check_pipe(native,&pipe).map_err(|_|Error::Security)?;
        self.worker.attach(Stream{pipe,client,token},principal).map_err(Error::Worker)?;
        Ok(progress)
    }
}
