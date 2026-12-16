//! First-instance local pipe creation with the DACL supplied to
//! CreateNamedPipeW. No post-creation repair, arbitrary names or raw FFI.
//! interprocess creates a spare instance during accept; the caller must
//! close the listener before admitting the returned stream.
use super::{Error,acl,principal::Principal};
use interprocess::os::windows::{
    named_pipe::{PipeListenerOptions,pipe_mode::Bytes,tokio::{PipeListener,PipeListenerOptionsExt,DuplexPipeStream}},
    security_descriptor::SecurityDescriptor,
};
use std::{io,num::NonZeroU8,os::windows::io::{AsHandle,AsRawHandle,BorrowedHandle,RawHandle},
    pin::Pin,task::{Context,Poll,Waker}};
use tokio::io::{AsyncRead,AsyncWrite,ReadBuf};
use widestring::U16CString;

const PREFIX:&str=r"\\.\pipe\rustollama-claude-";
pub(crate) const INSTANCE_LIMIT:u8=2;
#[derive(Clone,PartialEq,Eq)]
pub struct PipeName(String);
impl PipeName{
    pub fn parse(name:&str)->Result<Self,Error>{
        let suffix=name.strip_prefix(PREFIX).ok_or(Error::Path)?;
        if suffix.len()!=64||!suffix.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))||
            suffix.bytes().all(|b|b==b'0'){return Err(Error::Path);}
        Ok(Self(name.to_owned()))
    }
    pub fn as_str(&self)->&str{&self.0}
    fn fresh()->Result<Self,Error>{
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        let hex=nonce.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        Self::parse(&format!("{PREFIX}{hex}"))
    }
}
pub(crate) struct SecureListener{listener:PipeListener<Bytes,Bytes>,name:PipeName}
impl SecureListener{
    pub(crate) fn bind(principal:&Principal)->Result<Self,Error>{
        principal.recheck()?;
        let name=PipeName::fresh()?;
        // No explicit group: the pinned interprocess descriptor clone has a
        // group/owner setter issue. The owner and DACL are supplied explicitly.
        let sid=principal.sid();
        let sddl=U16CString::from_str(format!("O:{sid}D:P(A;;GA;;;{sid})(A;;GA;;;SY)"))
            .map_err(|_|Error::Path)?;
        let descriptor=SecurityDescriptor::deserialize(&sddl).map_err(|_|Error::Path)?;
        // Pinned create_tokio sets FILE_FLAG_FIRST_PIPE_INSTANCE on the first
        // native call and PIPE_REJECT_REMOTE_CLIENTS, with these attributes.
        let options=PipeListenerOptions::new().path(name.as_str())
            .instance_limit(NonZeroU8::new(INSTANCE_LIMIT))
            .accept_remote(false).inheritable(false)
            .input_buffer_size_hint(8192).output_buffer_size_hint(8192)
            .security_descriptor(Some(descriptor));
        let listener=options.create_tokio_duplex::<Bytes>().map_err(|_|Error::Io)?;
        principal.recheck()?;
        Ok(Self{listener,name})
    }
    pub(crate) fn name(&self)->&PipeName{&self.name}
    pub(crate) async fn accept(&self)->Result<SecureServer,Error>{
        let pipe=self.listener.accept().await.map_err(|_|Error::Io)?;
        pipe.assume_flushed();
        if !pipe.is_server(){return Err(Error::Identity);}
        Ok(SecureServer{pipe})
    }
}
/// An accepted server stream from the private listener. The original Tokio
/// reactor stays inside interprocess. No arbitrary raw handle constructor or
/// blocking FlushFileBuffers. Drop intentionally discards unread output.
pub struct SecureServer{pipe:DuplexPipeStream<Bytes>}
impl AsHandle for SecureServer{
    fn as_handle(&self)->BorrowedHandle<'_>{self.pipe.as_handle()}
}
impl AsRawHandle for SecureServer{
    fn as_raw_handle(&self)->RawHandle{self.pipe.as_raw_handle()}
}
impl SecureServer{
    pub(crate) fn try_read(&mut self,output:&mut [u8])->io::Result<usize>{
        let mut buf=ReadBuf::new(output);
        let mut cx=Context::from_waker(Waker::noop());
        match Pin::new(&mut self.pipe).poll_read(&mut cx,&mut buf){
            Poll::Pending=>Err(io::ErrorKind::WouldBlock.into()),
            Poll::Ready(Ok(()))=>Ok(buf.filled().len()),
            Poll::Ready(Err(e))=>Err(e),
        }
    }
    pub(crate) fn try_write(&mut self,input:&[u8])->io::Result<usize>{
        let mut cx=Context::from_waker(Waker::noop());
        let result=Pin::new(&mut self.pipe).poll_write(&mut cx,input);
        // No background limbo/flush after protocol failure or cancellation.
        self.pipe.assume_flushed();
        match result{Poll::Pending=>Err(io::ErrorKind::WouldBlock.into()),Poll::Ready(result)=>result}
    }
}
impl Drop for SecureServer{
    fn drop(&mut self){self.pipe.assume_flushed();}
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn only_random_local_namespace_is_accepted(){
        let name=format!("{PREFIX}{}","a1".repeat(32));
        assert_eq!(PipeName::parse(&name).unwrap().as_str(),name);
        for name in [
            format!("{PREFIX}{}","0".repeat(64)),
            format!("{PREFIX}{}","A".repeat(64)),
            format!("{PREFIX}{}","a".repeat(63)),
            format!(r"\\host\pipe\rustollama-claude-{}","a".repeat(64)),
            format!(r"\\.\pipe\other-{}","a".repeat(64)),
            format!("{PREFIX}{}\\child","a".repeat(64)),
        ]{assert!(PipeName::parse(&name).is_err());}
    }
    #[tokio::test]
    #[ignore="interactive Windows native fixture; no provider credentials"]
    async fn created_pipe_has_private_acl_and_spare_is_discarded(){
        let principal=Principal::current().unwrap();
        let listener=SecureListener::bind(&principal).unwrap();
        let client=tokio::net::windows::named_pipe::ClientOptions::new()
            .open(listener.name().as_str()).unwrap();
        let pipe=tokio::time::timeout(std::time::Duration::from_secs(3),listener.accept())
            .await.unwrap().unwrap();
        drop(listener);
        acl::check_pipe(&principal,&pipe).unwrap();
        acl::check_pipe(&principal,&client).unwrap();
        assert_eq!(client.info().unwrap().max_instances,u32::from(INSTANCE_LIMIT));
    }
}

/// The product exchange uses the common bounded protobuf framing. Its
/// final acknowledgement proves receipt; do not invoke FlushFileBuffers
/// or allow a blocking flush/drop after a poisoned connection.
#[cfg(feature="windows-product-ipc")]
impl AsyncRead for SecureServer{
    fn poll_read(mut self:Pin<&mut Self>,cx:&mut Context<'_>,buf:&mut ReadBuf<'_>)->Poll<io::Result<()>>{
        Pin::new(&mut self.pipe).poll_read(cx,buf)
    }
}
#[cfg(feature="windows-product-ipc")]
impl AsyncWrite for SecureServer{
    fn poll_write(mut self:Pin<&mut Self>,cx:&mut Context<'_>,buf:&[u8])->Poll<io::Result<usize>>{
        let result=Pin::new(&mut self.pipe).poll_write(cx,buf);
        self.pipe.assume_flushed();
        result
    }
    fn poll_flush(self:Pin<&mut Self>,_cx:&mut Context<'_>)->Poll<io::Result<()>>{
        // Byte writes are already submitted; the protocol's ACK, not
        // FlushFileBuffers, establishes remote receipt.
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self:Pin<&mut Self>,_cx:&mut Context<'_>)->Poll<io::Result<()>>{
        Poll::Ready(Ok(()))
    }
}
