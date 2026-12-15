//! Native Windows byte-mode named pipe transport, created with an explicit
//! protected owner DACL. No arbitrary handle, remote/TCP or default DACL
//! fallback. Trusted launcher and connection authority are still required.
use super::{Authority,Error as WorkerError,Host,Principal,Progress,Worker};
use crate::claude::manual::{ProcessRef,os_identity::WindowsRetained,
    native::catalog::windows::{acl,pipe_peer,principal::{Principal as NativePrincipal,PeerPin},
        secure_pipe::{PipeName,SecureListener,SecureServer}}};
use std::{future::Future,io::{self,Read,Write},task::{Context,Poll,Waker},time::{Duration,Instant}};
const ACCEPT_LIMIT:Duration=Duration::from_secs(30);
pub mod broker;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Security,Shape,Io,Busy,Closed,Worker(WorkerError)}
/// The endpoint establishes protected DACL, local first-instance creation,
/// non-inheritable handles and actual client PID/session/process token.
/// Security independently binds the trusted launcher and connection-level
/// token/authority. A caller-supplied SID, PID or wire grant never suffices.
/// These methods must be bounded and must not expose raw terminal data.
pub trait Security{
    fn verify_connection(&mut self,pipe:&SecureServer)->Result<(),Error>;
    fn admit(&mut self,pipe:&SecureServer)->Result<Principal,Error>;
    fn revalidate(&mut self,pipe:&SecureServer,principal:&Principal)->Result<(),Error>;
    /// Independently supply the expected trusted launcher process identity.
    /// The endpoint also queries the actual pipe PID and session itself;
    /// a PID from wire input or the Principal is never sufficient.
    fn client_process(&mut self,_pipe:&SecureServer,_principal:&Principal)->Result<ProcessRef,Error>{
        Err(Error::Security)
    }
}
/// Actual unbuffered nonblocking pipe adapter, consumed by the shared worker.
/// There is no constructor accepting raw/unverified handles for general use.
pub struct Stream{pipe:SecureServer,client:WindowsRetained,token:PeerPin}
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
/// At most one accepted application peer. The library needs one spare
/// listening instance during accept; it is closed before attach. Rearming
/// creates a fresh random name and never reconnects an old peer.
pub struct Endpoint<H:Host,A:Authority,B:Security>{
    worker:Worker<H,A,Stream>,waiting:Option<(SecureListener,Instant)>,security:B,closed:bool,
    native:Option<NativePrincipal>,
}
impl<H:Host,A:Authority,B:Security> Endpoint<H,A,B>{
    pub fn new(worker:Worker<H,A,Stream>,security:B)->Self{
        Self{worker,waiting:None,security,closed:false,native:None}
    }
    /// Create a new local pipe with its protected descriptor from the
    /// first native CreateNamedPipe call. Return only the private rendezvous
    /// name to the trusted launcher, not a handle or bearer credential.
    pub fn arm(&mut self)->Result<PipeName,Error>{
        if self.closed{return Err(Error::Closed);}
        if self.waiting.is_some()||!self.worker.quiescent(){return Err(Error::Busy);}
        let native=NativePrincipal::current().map_err(|_|Error::Security)?;
        if native.owner()!=super::super::current_binding(&self.worker.control).owner(){
            return Err(Error::Security);
        }
        let listener=SecureListener::bind(&native).map_err(|_|Error::Security)?;
        let name=listener.name().clone();
        native.recheck().map_err(|_|Error::Security)?;
        if let Some(old)=&self.native{old.recheck().map_err(|_|Error::Security)?;}
        self.native=Some(native);
        self.waiting=Some((listener,Instant::now()));Ok(name)
    }
    pub fn quiescent(&self)->bool{self.waiting.is_none()&&self.worker.quiescent()}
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
        let Some((listener,armed))=self.waiting.as_ref() else{return Ok(progress);};
        if armed.elapsed()>=ACCEPT_LIMIT{self.waiting.take();return Err(Error::Io);}
        // Poll connect once. The accepted stream and replacement listener
        // are returned together by interprocess; dispose of the replacement
        // before any Security callback or application frame is processed.
        let ready={
            let mut cx=Context::from_waker(Waker::noop());
            let mut future=std::pin::pin!(listener.accept());
            future.as_mut().poll(&mut cx)
        };
        let pipe=match ready{
            Poll::Pending=>return Ok(progress),
            Poll::Ready(Err(_))=>{self.waiting.take();return Err(Error::Io);}
            Poll::Ready(Ok(pipe))=>pipe,
        };
        drop(self.waiting.take());
        let native=self.native.as_ref().ok_or(Error::Security)?;
        acl::check_pipe(native,&pipe).map_err(|_|Error::Security)?;
        self.security.verify_connection(&pipe)?;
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
