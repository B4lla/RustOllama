//! Real local socket client for trusted desktop/CLI integration. No launch,
//! automatic reconnect, credential exchange or model-accessible input.
//! The caller must acquire the expected daemon process identity from its
//! trusted launcher, not a wire field or a PID typed by an untrusted client.
use super::{Client,ConnectionBinding,Operation,Snapshot,MAX_FRAME};
use super::super::worker::linux::SOCKET_NAME;
use crate::claude::manual::{ProcessRef,os_identity::pidfd::Retained};
use ai_ipc::linux::{checked_directory,local_uid};
use std::{fs,os::unix::fs::{FileTypeExt,MetadataExt},path::Path,time::Duration};
use tokio::{io::{AsyncReadExt,AsyncWriteExt},net::UnixStream,time::timeout};

const DEADLINE:Duration=Duration::from_secs(5);
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Path,Peer,Io,Timeout,Protocol(super::Error)}
/// The native stream is owned by this object. Exchanges consume self so
/// cancelling an in-flight future closes the connection rather than
/// leaving a partial frame or allowing reuse of an ambiguous request.
pub struct Session{stream:UnixStream,client:Client,daemon:Retained}
fn socket_stamp(path:&Path,uid:u32)->Result<(u64,u64,i64,i64),Error>{
    let m=fs::symlink_metadata(path).map_err(|_|Error::Path)?;
    if !m.file_type().is_socket()||m.uid()!=uid||m.mode()&0o777!=0o600||m.nlink()!=1{
        return Err(Error::Path);
    }
    Ok((m.dev(),m.ino(),m.ctime(),m.ctime_nsec()))
}
impl Session{
    /// Move this authenticated transport into the local desktop lifecycle.
    pub fn into_desktop(self)->super::desktop::Desktop<Self>{super::desktop::Desktop::new(self)}
    /// Same UID and the exact observed PID/start identity are prerequisites,
    /// not substitutes for the independent native human approval broker.
    pub async fn connect(dir:&Path,daemon:ProcessRef,binding:ConnectionBinding)->Result<Self,Error>{
        let dir=checked_directory(dir).map_err(|_|Error::Path)?;
        let uid=local_uid().map_err(|_|Error::Peer)?;
        let path=dir.join(SOCKET_NAME);
        let expected_pid=daemon.pid;
        let daemon=Retained::open(&daemon,None).map_err(|_|Error::Peer)?;
        let before=socket_stamp(&path,uid)?;
        let stream=timeout(DEADLINE,UnixStream::connect(&path)).await
            .map_err(|_|Error::Timeout)?.map_err(|_|Error::Io)?;
        let cred=stream.peer_cred().map_err(|_|Error::Peer)?;
        if cred.uid()!=uid||cred.pid().and_then(|p|u32::try_from(p).ok())!=Some(expected_pid){
            return Err(Error::Peer);
        }
        if socket_stamp(&path,uid)?!=before{return Err(Error::Path);}
        daemon.require_alive(None).map_err(|_|Error::Peer)?;
        Ok(Self{stream,client:Client::new(binding),daemon})
    }
    pub fn snapshot(&self)->Option<&Snapshot>{self.client.snapshot()}
    pub fn binding(&self)->&ConnectionBinding{self.client.binding()}
    pub fn can_request(&self,operation:Operation)->bool{self.client.can_request(operation)}
    /// One complete request/reply under one deadline, including all partial
    /// reads/writes. Any transport, protocol or peer error consumes and drops
    /// self. Never retry a potentially executed effect automatically.
    pub async fn exchange(mut self,operation:Operation)->Result<Self,Error>{
        self.daemon.require_alive(None).map_err(|_|Error::Peer)?;
        let request=self.client.request(operation).map_err(Error::Protocol)?;
        let deadline=if matches!(operation,Operation::Open|Operation::Confirm|Operation::Resume){
            Duration::from_secs(30)
        }else{Duration::from_secs(12)};
        let response=timeout(deadline,async{
            self.stream.write_all(&request).await.map_err(|_|Error::Io)?;
            let mut header=[0u8;4];
            self.stream.read_exact(&mut header).await.map_err(|_|Error::Io)?;
            let n=u32::from_be_bytes(header) as usize;
            if n==0||n>MAX_FRAME{return Err(Error::Protocol(super::Error::Frame));}
            let mut frame=vec![0;4+n];
            frame[..4].copy_from_slice(&header);
            self.stream.read_exact(&mut frame[4..]).await.map_err(|_|Error::Io)?;
            Ok::<_,Error>(frame)
        }).await.map_err(|_|Error::Timeout)??;
        self.daemon.require_alive(None).map_err(|_|Error::Peer)?;
        self.client.accept(&response).map_err(Error::Protocol)?;
        Ok(self)
    }
    /// Dropping the stream signals EOF; only server-side cleanup can prove
    /// native process release. There is deliberately no resume-on-reconnect.
    pub fn disconnect(self){drop(self);}
}

impl super::desktop::Transport for Session{
    type Error=Error;
    fn binding(&self)->&ConnectionBinding{Session::binding(self)}
    fn snapshot(&self)->Option<&Snapshot>{Session::snapshot(self)}
    fn can_request(&self,op:Operation)->bool{Session::can_request(self,op)}
    fn exchange(self,op:Operation)->impl std::future::Future<Output=Result<Self,Self::Error>>{
        Session::exchange(self,op)
    }
}
