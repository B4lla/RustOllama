//! Opt-in Linux endpoint for the human Claude worker. Not the diagnostic
//! socket; no model, remote or scheduler routing. Same UID is a prerequisite,
//! never proof of human intent. Caller holds the daemon's instance lease and
//! supplies an independent broker; a Tokio IO-enabled runtime is required.
use super::{Authority, Error as WorkerError, Host, Principal, Progress, Worker};
use ai_ipc::linux::{checked_directory, local_uid};
use std::{
    fs, io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

pub const SOCKET_NAME: &str = "claude-human-v1.sock";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Path,
    Io,
    Peer,
    Denied,
    Worker(WorkerError),
}
/// Kernel-observed UID and PID at connection establishment. Not a durable
/// process identity, credential or reusable action grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIdentity {
    pub uid: u32,
    pub pid: i32,
}
/// Trusted local broker binds the accepted peer to a fresh authenticated
/// human connection. No identity fields are read from socket payloads.
/// Authority must independently revalidate the resulting principal.
pub trait Admission {
    fn principal(&mut self, peer: PeerIdentity) -> Result<Principal, Error>;
}
/// Offline maintenance only: the caller holds both instance and journal
/// leases. A reachable, inaccessible, timed-out or replaced socket is never
/// removed. No claim about native process or terminal release follows.
pub async fn remove_abandoned_socket(dir: &Path) -> Result<bool, Error> {
    use std::time::Duration;
    let uid = local_uid().map_err(|_| Error::Peer)?;
    let dir = checked_directory(dir).map_err(|_| Error::Path)?;
    let path = dir.join(SOCKET_NAME);
    fn stamp(path: &Path, uid: u32) -> Result<Option<(u64, u64, i64, i64)>, Error> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Io),
        };
        if !meta.file_type().is_socket()
            || meta.uid() != uid
            || meta.mode() & 0o777 != 0o600
            || meta.nlink() != 1
        {
            return Err(Error::Path);
        }
        Ok(Some((
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
        )))
    }
    let Some(before) = stamp(&path, uid)? else {
        return Ok(false);
    };
    match tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::UnixStream::connect(&path),
    )
    .await
    {
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => {}
        _ => return Err(Error::Denied),
    }
    if checked_directory(&dir).map_err(|_| Error::Path)? != dir
        || stamp(&path, uid)? != Some(before)
    {
        return Err(Error::Path);
    }
    fs::remove_file(&path).map_err(|_| Error::Io)?;
    // Report uncertainty if publication cannot be made durable; never retry
    // removal on the basis of an old inode observation.
    fs::File::open(&dir)
        .and_then(|f| f.sync_all())
        .map_err(|_| Error::Io)?;
    Ok(true)
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
    uid: u32,
    device: u64,
    inode: u64,
}
impl Listener {
    /// Never replace an occupied endpoint. Caller owns exclusive instance
    /// lease. Same-UID malicious filesystem changes remain out of scope.
    pub fn bind(dir: &Path) -> Result<Self, Error> {
        let uid = local_uid().map_err(|_| Error::Peer)?;
        let path = checked_directory(dir)
            .map_err(|_| Error::Path)?
            .join(SOCKET_NAME);
        let socket = UnixListener::bind(&path).map_err(|_| Error::Io)?;
        let meta = fs::symlink_metadata(&path).map_err(|_| Error::Io)?;
        let listener = Self {
            socket,
            path,
            uid,
            device: meta.dev(),
            inode: meta.ino(),
        };
        fs::set_permissions(&listener.path, fs::Permissions::from_mode(0o600))
            .map_err(|_| Error::Io)?;
        listener
            .socket
            .set_nonblocking(true)
            .map_err(|_| Error::Io)?;
        listener.check()?;
        Ok(listener)
    }
    fn check(&self) -> Result<(), Error> {
        let meta = fs::symlink_metadata(&self.path).map_err(|_| Error::Path)?;
        if !meta.file_type().is_socket()
            || meta.uid() != self.uid
            || meta.mode() & 0o777 != 0o600
            || meta.dev() != self.device
            || meta.ino() != self.inode
            || meta.nlink() != 1
        {
            return Err(Error::Path);
        }
        Ok(())
    }
    /// One nonblocking accept. Check kernel credentials before handing the
    /// stream to the worker or invoking the human admission broker.
    fn accept(&self) -> Result<Option<(UnixStream, PeerIdentity)>, Error> {
        self.check()?;
        let (stream, _) = match self.socket.accept() {
            Ok(pair) => pair,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(Error::Io),
        };
        stream.set_nonblocking(true).map_err(|_| Error::Io)?;
        // Tokio exposes SO_PEERCRED safely; no own unsafe or raw descriptor
        // access. Return the same socket, unbuffered, to the synchronous worker.
        let stream = tokio::net::UnixStream::from_std(stream).map_err(|_| Error::Io)?;
        let cred = stream.peer_cred().map_err(|_| Error::Peer)?;
        let pid = cred.pid().filter(|pid| *pid > 0).ok_or(Error::Peer)?;
        if cred.uid() != self.uid {
            return Err(Error::Peer);
        }
        let stream = stream.into_std().map_err(|_| Error::Io)?;
        Ok(Some((stream, PeerIdentity { uid: self.uid, pid })))
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if let Ok(meta) = fs::symlink_metadata(&self.path) {
            if meta.file_type().is_socket()
                && meta.uid() == self.uid
                && meta.dev() == self.device
                && meta.ino() == self.inode
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}
/// Daemon-side endpoint owner. The outer daemon must schedule tick even
/// after shutdown until quiescent; dropping is not proof of tree release.
/// No concrete provider platform or human consent broker is constructed here.
pub struct Endpoint<H: Host, A: Authority, B: Admission> {
    listener: Option<Listener>,
    worker: Worker<H, A, UnixStream>,
    broker: B,
}
impl<H: Host, A: Authority, B: Admission> Endpoint<H, A, B> {
    pub fn new(listener: Listener, worker: Worker<H, A, UnixStream>, broker: B) -> Self {
        Self {
            listener: Some(listener),
            worker,
            broker,
        }
    }
    pub fn quiescent(&self) -> bool {
        self.worker.quiescent()
    }
    pub fn owner_status(&self) -> crate::claude::manual::dispatch::control::OwnerStatus {
        self.worker.owner_status()
    }
    pub fn owner_attempt(&self) -> Option<&crate::claude::manual::AttemptId> {
        self.worker.owner_attempt()
    }
    pub fn owner_now(&mut self) -> Result<u64, Error> {
        self.worker.owner_now().map_err(Error::Worker)
    }
    /// Only the trusted daemon owner may reconcile before accepting peers.
    pub fn recover(&mut self) -> Result<(), Error> {
        self.worker.recover().map_err(Error::Worker)
    }
    pub fn tick(&mut self) -> Result<Progress, Error> {
        // Always poll existing process ownership first, even if accept
        // fails or the socket path has been replaced.
        let progress = self.worker.tick();
        if let Some(listener) = self.listener.as_ref() {
            if let Err(e) = listener.check() {
                self.shutdown()?;
                return Err(e);
            }
        }
        let progress = progress.map_err(Error::Worker)?;
        let Some(listener) = self.listener.as_ref() else {
            return Ok(progress);
        };
        if self.worker.connected() || !self.worker.quiescent() {
            return Ok(progress);
        }
        if let Some((stream, identity)) = listener.accept()? {
            let principal = self.broker.principal(identity)?;
            self.worker
                .attach(stream, principal)
                .map_err(Error::Worker)?;
        }
        Ok(progress)
    }
    /// Trusted in-process local event path, never a socket payload.
    pub fn local_terminal(
        &mut self,
        key: &crate::claude::manual::dispatch::control::SessionKey,
        sequence: u64,
        action: crate::claude::manual::live_surface::local_panel::LocalAction,
    ) -> Result<crate::claude::manual::live_surface::local_panel::LocalResult, Error> {
        let check = self.listener.as_ref().ok_or(Error::Denied)?.check();
        if let Err(e) = check {
            self.shutdown()?;
            return Err(e);
        }
        self.worker
            .local_terminal(key, sequence, action)
            .map_err(Error::Worker)
    }
    pub fn shutdown(&mut self) -> Result<(), Error> {
        self.listener.take();
        self.worker.shutdown().map_err(Error::Worker)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    fn private_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        d
    }
    #[tokio::test(flavor = "current_thread")]
    async fn actual_socket_peer_and_nonblocking_accept() {
        let d = private_dir();
        let l = Listener::bind(d.path()).unwrap();
        assert!(l.accept().unwrap().is_none());
        let client = UnixStream::connect(d.path().join(SOCKET_NAME)).unwrap();
        let (server, id) = l.accept().unwrap().unwrap();
        assert_eq!(id.uid, local_uid().unwrap());
        assert_eq!(id.pid as u32, std::process::id());
        use std::io::Read;
        assert_eq!(
            (&server).read(&mut [0u8; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(client);
        drop(server);
        drop(l);
        assert!(!d.path().join(SOCKET_NAME).exists());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn occupied_path_is_not_replaced() {
        let d = private_dir();
        let p = d.path().join(SOCKET_NAME);
        fs::write(&p, b"fixture").unwrap();
        assert!(matches!(Listener::bind(d.path()), Err(Error::Io)));
        assert_eq!(fs::read(&p).unwrap(), b"fixture");
    }
    #[tokio::test(flavor = "current_thread")]
    async fn replaced_socket_is_not_deleted() {
        let d = private_dir();
        let p = d.path().join(SOCKET_NAME);
        let l = Listener::bind(d.path()).unwrap();
        fs::remove_file(&p).unwrap();
        fs::write(&p, b"replacement").unwrap();
        assert_eq!(l.check(), Err(Error::Path));
        drop(l);
        assert_eq!(fs::read(&p).unwrap(), b"replacement");
    }
}

/// Process-pinned admission and human approval broker for trusted UI integration.
pub mod broker;
