//! Linux same-UID local diagnostic transport, not a product authorization broker.
//! Explicit trusted private directory; no Windows or remote fallback.
use crate::control::{self, ClientHello, ControlError, Operation, Reply, Request, ServerHello};
use std::{
    fs,
    future::Future,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::{
    net::{UnixListener, UnixStream},
    time::timeout,
};

pub const SOCKET_NAME: &str = "diagnostic-v1.sock";
pub const BROWSER_SOCKET_NAME: &str = "browser-v1.sock";
pub const HISTORY_SOCKET_NAME: &str = "history-v1.sock";
pub const PROVIDER_RUNTIME_SOCKET_NAME: &str = "provider-runtime-v1.sock";
pub const PROVIDER_AUTH_SOCKET_NAME: &str = "provider-auth-v1.sock";
pub const CLAUDE_RUNTIME_SOCKET_NAME: &str = "claude-runtime-v1.sock";
pub const CLAUDE_CATALOG_SOCKET_NAME: &str = "claude-catalog-v1.sock";
pub const PRODUCT_CREDENTIALS_SOCKET_NAME: &str = "product-credentials-v1.sock";
pub const CONNECTOR_CONSENT_SOCKET_NAME: &str = "connector-consent-v1.sock";
pub const SESSION_DEADLINE: Duration = Duration::from_secs(5);

/// Ask the kernel for our UID via a socket pair; no environment claim.
/// Blocking resident hosts have no Tokio context. Enter a short-lived
/// I/O runtime only in that case; do not block_on a nested runtime.
pub fn local_uid() -> Result<u32, ControlError> {
    fn sample()->Result<u32,ControlError>{
        let (a,_b)=UnixStream::pair()?;
        Ok(a.peer_cred()?.uid())
    }
    if tokio::runtime::Handle::try_current().is_ok(){return sample();}
    let runtime=tokio::runtime::Builder::new_current_thread().enable_io().build()?;
    let _entered=runtime.enter();
    sample()
}

/// A canonical private directory with only trusted/root-owned ancestors. A
/// root-owned sticky directory (e.g. /tmp) is permitted. Same-UID hostile code
/// and concurrent same-UID path replacement are outside this diagnostic scope.
pub fn checked_directory(dir: &Path) -> Result<PathBuf, ControlError> {
    let uid = local_uid()?;
    let input = fs::symlink_metadata(dir)?;
    if !input.is_dir() || input.uid() != uid || input.mode() & 0o077 != 0 {
        return Err(ControlError::Path);
    }
    // Check the lexical path before canonicalizing: canonicalization alone
    // silently follows intermediate symlinks and hides their existence.
    let absolute = std::path::absolute(dir)?;
    if absolute
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(ControlError::Path);
    }
    for ancestor in absolute.ancestors() {
        if !fs::symlink_metadata(ancestor)?.is_dir() {
            return Err(ControlError::Path);
        }
    }
    let canonical = fs::canonicalize(&absolute)?;
    let final_meta = fs::symlink_metadata(&canonical)?;
    if !final_meta.is_dir() || final_meta.uid() != uid || final_meta.mode() & 0o077 != 0 {
        return Err(ControlError::Path);
    }
    for ancestor in canonical.ancestors() {
        let meta = fs::symlink_metadata(ancestor)?;
        let root_sticky = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if !meta.is_dir()
            || (meta.uid() != uid && meta.uid() != 0)
            || (meta.mode() & 0o022 != 0 && !root_sticky)
        {
            return Err(ControlError::Path);
        }
    }
    Ok(canonical)
}
fn check_socket(path: &Path, uid: u32) -> Result<fs::Metadata, ControlError> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != uid || meta.mode() & 0o777 != 0o600 {
        return Err(ControlError::Path);
    }
    Ok(meta)
}
/// Explicit offline maintenance only. Caller must hold the same exclusive
/// instance-directory lease as Listener::bind throughout this operation.
/// A live, inaccessible, timed-out or replaced endpoint is never removed.
/// As for bind, hostile concurrent changes by the same UID are out of scope.
pub async fn remove_abandoned_socket(dir: &Path) -> Result<bool, ControlError> {
    remove_abandoned_named(dir, SOCKET_NAME).await
}

/// Explicit offline recovery of the read-only credential inventory socket.
/// Caller must retain the canonical instance lease and verify local owner.
pub async fn remove_abandoned_product_credentials_socket(dir: &Path) -> Result<bool, ControlError> {
    remove_abandoned_named(dir, PRODUCT_CREDENTIALS_SOCKET_NAME).await
}
async fn remove_abandoned_named(dir: &Path, name: &'static str) -> Result<bool, ControlError> {
    let uid = local_uid()?;
    let path = checked_directory(dir)?.join(name);
    let before = match fs::symlink_metadata(&path) {
        Ok(_) => check_socket(&path, uid)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if before.nlink() != 1 {
        return Err(ControlError::Path);
    }
    match timeout(SESSION_DEADLINE, UnixStream::connect(&path)).await {
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {}
        Err(_) => return Err(ControlError::Timeout),
        _ => return Err(ControlError::Path),
    }
    let after = check_socket(&path, uid)?;
    if (
        before.dev(),
        before.ino(),
        before.ctime(),
        before.ctime_nsec(),
    ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
        || after.nlink() != 1
    {
        return Err(ControlError::Path);
    }
    fs::remove_file(&path)?;
    Ok(true)
}
fn verify_peer(stream: &UnixStream, uid: u32) -> Result<(), ControlError> {
    if stream.peer_cred()?.uid() != uid {
        return Err(ControlError::Identity);
    }
    Ok(())
}

pub struct AuthenticatedPeer(UnixStream, u32);
impl AuthenticatedPeer {
    /// UID was obtained from SO_PEERCRED and matched to the local UID.
    pub fn uid(&self) -> u32 {
        self.1
    }
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
    uid: u32,
    device: u64,
    inode: u64,
}
impl Listener {
    /// Call while holding the existing database directory lease. Never unlink
    /// an occupied path, including stale sockets after a hard crash.
    pub fn bind(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, SOCKET_NAME)
    }

    /// Separate endpoint; never negotiate browser mutations on diagnostic IPC.
    pub fn bind_browser(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, BROWSER_SOCKET_NAME)
    }

    pub fn bind_history(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, HISTORY_SOCKET_NAME)
    }
    pub fn bind_provider_runtime(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, PROVIDER_RUNTIME_SOCKET_NAME)
    }
    /// Separate endpoint; only inert intents and redacted status.
    pub fn bind_provider_auth(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, PROVIDER_AUTH_SOCKET_NAME)
    }

    pub fn bind_claude_runtime(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, CLAUDE_RUNTIME_SOCKET_NAME)
    }
    pub fn bind_claude_catalog(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, CLAUDE_CATALOG_SOCKET_NAME)
    }
    /// Separate read-only credential status and account inventory endpoint.
    pub fn bind_product_credentials(dir: &Path) -> Result<Self, ControlError> {
        Self::bind_named(dir, PRODUCT_CREDENTIALS_SOCKET_NAME)
    }

    /// Separate private UI consent endpoint. Never reuse diagnostic IPC
    /// or accept a consent from a model/provider/worker connection.
    pub fn bind_connector_consent(dir:&Path)->Result<Self,ControlError>{
        Self::bind_named(dir,CONNECTOR_CONSENT_SOCKET_NAME)
    }
    fn bind_named(dir: &Path, name: &'static str) -> Result<Self, ControlError> {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(name);
        let socket = UnixListener::bind(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let listener = Self {
            socket,
            path,
            uid,
            device: meta.dev(),
            inode: meta.ino(),
        };
        fs::set_permissions(&listener.path, fs::Permissions::from_mode(0o600))?;
        check_socket(&listener.path, uid)?;
        Ok(listener)
    }
    /// Accept exactly one peer, and authenticate before reading any payload.
    /// A rejected connection is dropped rather than returned to dispatch.
    pub async fn accept(&self) -> Result<AuthenticatedPeer, ControlError> {
        let (stream, _) = self.socket.accept().await?;
        verify_peer(&stream, self.uid)?;
        Ok(AuthenticatedPeer(stream, self.uid))
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        // Never delete an unrelated file. Same-UID concurrent replacement is
        // outside the trust boundary; do not claim handle-relative containment.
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

/// Serve one negotiated request with a single deadline covering all I/O and
/// handler time. The only possible operation is one of the diagnostic enum.
pub async fn session<F, Fut>(peer: AuthenticatedPeer, dispatch: F) -> Result<(), ControlError>
where
    F: FnOnce(Operation, Request) -> Fut,
    Fut: Future<Output = Reply>,
{
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let hello: ClientHello = control::receive(&mut stream).await?;
        let negotiated = control::negotiate_hello(&hello)?;
        control::send(&mut stream, &negotiated).await?;
        let request: Request = control::receive(&mut stream).await?;
        let op = control::validate_request(&negotiated, &request)?;
        let reply = dispatch(op, request).await;
        control::validate_reply(op, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// Connect to a private socket and verify the server UID before sending hello.
pub async fn request(dir: &Path, op: Operation) -> Result<Reply, ControlError> {
    request_message(
        dir,
        Request {
            operation: op as i32,
            ..Default::default()
        },
    )
    .await
}

pub async fn request_message(dir: &Path, request: Request) -> Result<Reply, ControlError> {
    let op = Operation::try_from(request.operation).map_err(|_| ControlError::Unsupported)?;
    timeout(SESSION_DEADLINE, async {
        if op == Operation::Unspecified {
            return Err(ControlError::Unsupported);
        }
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        let hello = ClientHello {
            major: 1,
            minor: 0,
            capabilities: vec![op as i32],
        };
        control::send(&mut stream, &hello).await?;
        let agreed: ServerHello = control::receive(&mut stream).await?;
        if agreed.major != 1 || agreed.minor != 0 || agreed.capabilities.as_slice() != [op as i32] {
            return Err(ControlError::Incompatible);
        }
        control::validate_request(&agreed, &request)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        control::validate_reply(op, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// One authenticated browser request, with a separate bounded protocol.
/// No approval, runtime controls, or external network operation in this API.
pub async fn browser_session<F, Fut>(
    peer: AuthenticatedPeer,
    dispatch: F,
) -> Result<(), ControlError>
where
    F: FnOnce(u32, crate::browser::Request) -> Fut,
    Fut: Future<Output = crate::browser::Reply>,
{
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request = crate::browser::receive_request(&mut stream).await?;
        let expected = request.sequence;
        let reply = dispatch(uid, request).await;
        crate::browser::validate_reply(expected, &reply)?;
        crate::browser::send_reply(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

pub async fn browser_request(
    dir: &Path,
    request: crate::browser::Request,
) -> Result<crate::browser::Reply, ControlError> {
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(BROWSER_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        crate::browser::send_request(&mut stream, &request).await?;
        let reply = crate::browser::receive_reply(&mut stream).await?;
        crate::browser::validate_reply(request.sequence, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// One authenticated, bounded intent/status exchange. Synchronous dispatch
/// deliberately cannot await a subprocess or execute an authorization effect.
// Bound untrusted I/O separately from the durable operation. After admission,
// drain dispatch even if the client disconnects; a missing reply is uncertain.
pub async fn history_session<F, Fut>(
    peer: AuthenticatedPeer,
    dispatch: F,
) -> Result<(), ControlError>
where
    F: FnOnce(u32, crate::history::Request) -> Fut,
    Fut: Future<Output = crate::history::Reply>,
{
    let uid = peer.uid();
    let mut stream = peer.0;
    let request: crate::history::Request =
        timeout(SESSION_DEADLINE, crate::history::receive(&mut stream))
            .await
            .map_err(|_| ControlError::Timeout)??;
    crate::history::validate_request(&request)?;
    let reply = dispatch(uid, request.clone()).await;
    crate::history::validate_reply(&request, &reply)?;
    timeout(SESSION_DEADLINE, crate::history::send(&mut stream, &reply))
        .await
        .map_err(|_| ControlError::Timeout)?
}
pub async fn history_request(
    dir: &Path,
    request: crate::history::Request,
) -> Result<crate::history::Reply, ControlError> {
    crate::history::validate_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(HISTORY_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        crate::history::send(&mut stream, &request).await?;
        let reply = crate::history::receive(&mut stream).await?;
        crate::history::validate_reply(&request, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// One bounded exchange with the in-memory intent queue. No provider
/// effect occurs under the IPC deadline or within the dispatcher.
pub async fn provider_runtime_session(
    peer: AuthenticatedPeer,
    dispatch: impl FnOnce(u32, crate::provider_runtime::Request) -> crate::provider_runtime::Reply,
) -> Result<(), ControlError> {
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request: crate::provider_runtime::Request = control::receive(&mut stream).await?;
        crate::provider_runtime::validate_request(&request)?;
        let reply = dispatch(uid, request.clone());
        crate::provider_runtime::validate_exchange(&request, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}
pub async fn provider_runtime_request(
    dir: &Path,
    request: crate::provider_runtime::Request,
) -> Result<crate::provider_runtime::Reply, ControlError> {
    crate::provider_runtime::validate_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(PROVIDER_RUNTIME_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        crate::provider_runtime::validate_exchange(&request, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// Fetch one immutable progressive response item, not an unbounded stream.
/// The caller may refresh the status explicitly if this snapshot changes.
/// All exchanges use the existing authenticated request path.
pub async fn provider_runtime_response(
    dir: &Path,
    snapshot: crate::provider_runtime::Snapshot,
    index: u32,
    sequence: &mut u64,
) -> Result<crate::provider_runtime::ResponseItem, ControlError> {
    let mut assembly = crate::provider_runtime::ResponseAssembler::new(snapshot, index)?;
    // A 64 KiB item needs at most 65 UTF-8-aligned 1024-byte chunks.
    for _ in 0..66 {
        *sequence = sequence.checked_add(1).ok_or(ControlError::Invalid)?;
        let request = assembly.request(*sequence)?;
        let reply = provider_runtime_request(dir, request.clone()).await?;
        if assembly.push(&request, &reply)? {
            return assembly.finish();
        }
    }
    Err(ControlError::Invalid)
}
/// Fetch the token summary and up to sixteen windows from one snapshot.
/// Refuse mixed payloads and duplicate buckets even if the server replies
/// with a matching snapshot number.
pub async fn provider_runtime_usage(
    dir: &Path,
    snapshot: &crate::provider_runtime::Snapshot,
    sequence: &mut u64,
) -> Result<Vec<crate::provider_runtime::UsagePage>, ControlError> {
    let mut pages: Vec<crate::provider_runtime::UsagePage> = Vec::new();
    if snapshot.window_count > crate::provider_runtime::MAX_WINDOWS {
        return Err(ControlError::Invalid);
    }
    for index in 0..snapshot.window_count.max(1) {
        *sequence = sequence.checked_add(1).ok_or(ControlError::Invalid)?;
        let reply = provider_runtime_request(dir, snapshot.usage_request(*sequence, index)).await?;
        snapshot.matches(&reply)?;
        let page = reply.usage.ok_or(ControlError::Invalid)?;
        if let Some(first) = pages.first() {
            if first.tokens != page.tokens
                || first.model != page.model
                || first.quota_observed_ms != page.quota_observed_ms
                || first.quota_expires_ms != page.quota_expires_ms
                || first.ordinary_usage_allowed != page.ordinary_usage_allowed
                || pages.iter().any(|p| {
                    p.window
                        .as_ref()
                        .zip(page.window.as_ref())
                        .is_some_and(|(a, b)| a.bucket == b.bucket)
                })
            {
                return Err(ControlError::Invalid);
            }
        }
        pages.push(page);
    }
    Ok(pages)
}

pub async fn provider_auth_session(
    peer: AuthenticatedPeer,
    dispatch: impl FnOnce(u32, crate::provider_auth::Request) -> crate::provider_auth::Reply,
) -> Result<(), ControlError> {
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request: crate::provider_auth::Request = control::receive(&mut stream).await?;
        crate::provider_auth::validate_request(&request)?;
        let sequence = request.sequence;
        let reply = dispatch(uid, request);
        crate::provider_auth::validate_reply(sequence, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}
pub async fn provider_auth_request(
    dir: &Path,
    request: crate::provider_auth::Request,
) -> Result<crate::provider_auth::Reply, ControlError> {
    crate::provider_auth::validate_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(PROVIDER_AUTH_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        crate::provider_auth::validate_reply(request.sequence, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

pub async fn claude_runtime_session(
    peer: AuthenticatedPeer,
    dispatch: impl FnOnce(u32, crate::claude_runtime::Request) -> crate::claude_runtime::Reply,
) -> Result<(), ControlError> {
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request: crate::claude_runtime::Request = control::receive(&mut stream).await?;
        crate::claude_runtime::validate_request(&request)?;
        let reply = dispatch(uid, request.clone());
        crate::claude_runtime::validate_exchange(&request, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}
pub async fn claude_runtime_request(
    dir: &Path,
    request: crate::claude_runtime::Request,
) -> Result<crate::claude_runtime::Reply, ControlError> {
    crate::claude_runtime::validate_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(CLAUDE_RUNTIME_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        crate::claude_runtime::validate_exchange(&request, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// Selection-bound Linux transport for the graphical client. Clock values
/// must come from the daemon's monotonic time domain, not wall time.
pub struct ClaudeRuntimeClient {
    directory: std::path::PathBuf,
    snapshot: crate::claude_runtime::ClientSnapshot,
}
impl ClaudeRuntimeClient {
    pub fn new(dir: &Path, session: String, account: String) -> Result<Self, ControlError> {
        Ok(Self {
            directory: checked_directory(dir)?,
            snapshot: crate::claude_runtime::ClientSnapshot::new(session, account)?,
        })
    }
    pub fn new_for_conversation(dir:&Path,session:String,account:String,conversation:String)->Result<Self,ControlError>{
        Ok(Self{directory:checked_directory(dir)?,
            snapshot:crate::claude_runtime::ClientSnapshot::new_for_conversation(session,account,conversation)?})
    }
    pub fn select(&mut self, session: String, account: String) -> Result<(), ControlError> {
        self.snapshot.clear();
        self.snapshot = crate::claude_runtime::ClientSnapshot::new(session, account)?;
        Ok(())
    }
    pub fn select_for_conversation(&mut self,session:String,account:String,conversation:String)->Result<(),ControlError>{
        self.snapshot.clear();
        self.snapshot=crate::claude_runtime::ClientSnapshot::new_for_conversation(session,account,conversation)?;
        Ok(())
    }
    pub fn disconnect(&mut self) {
        self.snapshot.clear();
    }
    pub fn presentation(&mut self, now: u64) -> Option<crate::claude_runtime::Presentation> {
        self.snapshot.presentation(now)
    }
    pub fn status(&mut self, now: u64) -> Option<&crate::claude_runtime::Reply> {
        self.snapshot.status(now)
    }
    pub fn observation(&mut self, now: u64) -> Option<&crate::claude_runtime::Observation> {
        self.snapshot.observation(now)
    }
    async fn exchange(
        &mut self,
        op: crate::claude_runtime::Operation,
        clock: &mut impl FnMut() -> u64,
    ) -> Result<(), ControlError> {
        let q = match self.snapshot.request(op, clock()) {
            Ok(q) => q,
            Err(e) => {
                self.snapshot.clear();
                return Err(e);
            }
        };
        let r = match claude_runtime_request(&self.directory, q.clone()).await {
            Ok(r) => r,
            Err(e) => {
                self.snapshot.clear();
                return Err(e);
            }
        };
        self.snapshot.accept(&q, r, clock())
    }
    /// At most two exchanges; no background loop or provider action.
    pub async fn refresh(&mut self, mut clock: impl FnMut() -> u64) -> Result<(), ControlError> {
        use crate::claude_runtime::Operation;
        self.exchange(Operation::Status, &mut clock).await?;
        if self
            .snapshot
            .status(clock())
            .is_some_and(|r| r.observation_available)
        {
            self.exchange(Operation::ReadObservation, &mut clock)
                .await?;
        }
        Ok(())
    }
    pub async fn propose_stop(
        &mut self,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), ControlError> {
        self.exchange(crate::claude_runtime::Operation::ProposeStop, &mut clock)
            .await
    }
    pub async fn withdraw_stop(
        &mut self,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), ControlError> {
        self.exchange(crate::claude_runtime::Operation::WithdrawStop, &mut clock)
            .await
    }
}

pub async fn claude_catalog_session<F, Fut>(
    peer: AuthenticatedPeer,
    dispatch: F,
) -> Result<(), ControlError>
where
    F: FnOnce(u32, crate::claude_runtime::CatalogRequest) -> Fut,
    Fut: Future<Output = crate::claude_runtime::CatalogReply>,
{
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request: crate::claude_runtime::CatalogRequest = control::receive(&mut stream).await?;
        crate::claude_runtime::validate_catalog_request(&request)?;
        let reply = dispatch(uid, request.clone()).await;
        crate::claude_runtime::validate_catalog_exchange(&request, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}
pub async fn claude_catalog_request(
    dir: &Path,
    request: crate::claude_runtime::CatalogRequest,
) -> Result<crate::claude_runtime::CatalogReply, ControlError> {
    crate::claude_runtime::validate_catalog_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(CLAUDE_CATALOG_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        crate::claude_runtime::validate_catalog_exchange(&request, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// One bounded authenticated credential inventory exchange. The dispatch
/// callback may read metadata only; no journal write or approval is allowed.
pub async fn product_credentials_session<F, Fut>(
    peer: AuthenticatedPeer,
    dispatch: F,
) -> Result<(), ControlError>
where
    F: FnOnce(u32, crate::product_credentials::Request) -> Fut,
    Fut: Future<Output = crate::product_credentials::Reply>,
{
    let uid = peer.uid();
    let mut stream = peer.0;
    timeout(SESSION_DEADLINE, async {
        let request: crate::product_credentials::Request = control::receive(&mut stream).await?;
        crate::product_credentials::validate_request(&request)?;
        let reply = dispatch(uid, request.clone()).await;
        crate::product_credentials::validate_reply(&request, &reply)?;
        control::send(&mut stream, &reply).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}
/// Read native profile metadata from the existing credential service.
pub async fn product_claude_profiles_request(
    dir:&Path,after:&str,sequence:u64,
)->Result<crate::product_credentials::ClaudeProfilePage,ControlError>{
    use crate::product_credentials as wire;
    let request=wire::Request{version:wire::VERSION,sequence,operation:wire::Operation::ClaudeProfiles as i32,
        after_id:after.into(),after_epoch:0};
    let reply=product_credentials_request(dir,request.clone()).await?;
    wire::ClaudeProfilePage::from_reply(&request,reply)
}

/// Read an explicitly published native diagnostic; no authentication effect.
pub async fn product_claude_diagnostic_request(
    dir:&Path,profile_id:&str,sequence:u64,
)->Result<crate::product_credentials::ClaudeDiagnosticSnapshot,ControlError>{
    use crate::product_credentials as wire;
    let request=wire::Request{version:wire::VERSION,sequence,operation:wire::Operation::ClaudeDiagnostic as i32,
        after_id:profile_id.into(),after_epoch:0};
    let requested_at=std::time::Instant::now();
    let reply=product_credentials_request(dir,request.clone()).await?;
    wire::ClaudeDiagnosticSnapshot::from_reply(&request,reply,requested_at)
}

pub async fn product_credentials_request(
    dir: &Path,
    request: crate::product_credentials::Request,
) -> Result<crate::product_credentials::Reply, ControlError> {
    crate::product_credentials::validate_request(&request)?;
    timeout(SESSION_DEADLINE, async {
        let uid = local_uid()?;
        let path = checked_directory(dir)?.join(PRODUCT_CREDENTIALS_SOCKET_NAME);
        check_socket(&path, uid)?;
        let mut stream = UnixStream::connect(path).await?;
        verify_peer(&stream, uid)?;
        control::send(&mut stream, &request).await?;
        let reply = control::receive(&mut stream).await?;
        crate::product_credentials::validate_reply(&request, &reply)?;
        Ok(reply)
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

/// One authenticated foreground consent channel, with strict sequence and
/// a single outstanding challenge. The trusted UI is a separate process.
/// Same-UID malicious code is outside the local IPC threat model.
pub struct ConnectorConsentPeer{
    peer:AuthenticatedPeer,next:u64,closed:bool,
}
impl ConnectorConsentPeer{
    pub fn new(peer:AuthenticatedPeer)->Self{Self{peer,next:1,closed:false}}
    pub fn uid(&self)->u32{self.peer.uid()}
    /// Outside a challenge the UI must not send anything. EOF or an
    /// unsolicited frame retires this peer, even if no review is pending.
    /// No bytes consumed here may be used for a later approval.
    pub async fn idle_input(&self)->Result<(),ControlError>{
        loop{
            self.peer.0.readable().await?;
            let mut byte=[0u8;1];
            match self.peer.0.try_read(&mut byte){
                Ok(_)=>return Err(ControlError::Invalid),
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>continue,
                Err(e)=>return Err(e.into()),
            }
        }
    }
    pub async fn review(&mut self,challenge:&crate::connector_consent::Challenge,remaining:Duration)
        ->Result<bool,ControlError>{
        use crate::connector_consent as wire;
        if self.closed||challenge.sequence!=self.next||remaining.is_zero()||remaining>Duration::from_secs(60){
            self.closed=true;return Err(ControlError::Invalid);
        }
        let result=timeout(remaining,async{
            verify_peer(&self.peer.0,self.peer.1)?;
            wire::validate_challenge(challenge)?;
            control::send(&mut self.peer.0,challenge).await?;
            let answer:wire::Answer=control::receive(&mut self.peer.0).await?;
            verify_peer(&self.peer.0,self.peer.1)?;
            wire::validate_answer(challenge,&answer)
        }).await.map_err(|_|ControlError::Timeout).and_then(|r|r);
        match result{
            Ok(v)=>{self.next=self.next.checked_add(1).ok_or(ControlError::Invalid)?;Ok(v)},
            Err(e)=>{self.closed=true;Err(e)},
        }
    }
}
/// Private UI client: the decision only echoes the currently displayed
/// challenge. No arbitrary request/approval generation from this endpoint.
pub struct ConnectorConsentClient{
    stream:UnixStream,uid:u32,next:u64,pending:Option<crate::connector_consent::Challenge>,closed:bool,
}
impl ConnectorConsentClient{
    pub async fn connect(dir:&Path)->Result<Self,ControlError>{
        timeout(SESSION_DEADLINE,async{
            let uid=local_uid()?;let path=checked_directory(dir)?.join(CONNECTOR_CONSENT_SOCKET_NAME);
            check_socket(&path,uid)?;
            let stream=UnixStream::connect(path).await?;verify_peer(&stream,uid)?;
            Ok(Self{stream,uid,next:1,pending:None,closed:false})
        }).await.map_err(|_|ControlError::Timeout)?
    }
    pub async fn next_review(&mut self)->Result<crate::connector_consent::Challenge,ControlError>{
        use crate::connector_consent as wire;
        if self.closed||self.pending.is_some(){self.closed=true;return Err(ControlError::Invalid);}
        let result=timeout(Duration::from_secs(300),async{
            verify_peer(&self.stream,self.uid)?;
            let c:wire::Challenge=control::receive(&mut self.stream).await?;
            wire::validate_challenge(&c)?;
            if c.sequence!=self.next{return Err(ControlError::Invalid);}
            Ok(c)
        }).await.map_err(|_|ControlError::Timeout).and_then(|r|r);
        match result{
            Ok(c)=>{self.pending=Some(c.clone());Ok(c)},
            Err(e)=>{self.closed=true;Err(e)},
        }
    }
    /// Require the UI's independently selected scope and current wall
    /// clock before returning anything for display. A mismatch closes the
    /// session instead of selecting the conversation from the challenge.
    pub async fn next_scoped_review(&mut self,scope:&crate::connector_consent::ReviewScope,
        now:impl FnOnce()->Option<u64>)->Result<crate::connector_consent::Challenge,ControlError>{
        let c=self.next_review().await?;
        let valid=scope.check(&c).and_then(|_|crate::connector_consent::remaining(
            &c,now().ok_or(ControlError::Timeout)?).map(|_|()));
        if let Err(e)=valid{self.closed=true;self.pending=None;return Err(e);}
        Ok(c)
    }
    pub async fn respond(&mut self,displayed:&crate::connector_consent::Challenge,approved:bool)
        ->Result<(),ControlError>{
        if self.closed||self.pending.as_ref()!=Some(displayed){
            self.closed=true;return Err(ControlError::Invalid);
        }
        let c=self.pending.take().ok_or(ControlError::Invalid)?;
        let answer=crate::connector_consent::Answer::for_challenge(&c,approved);
        let result=timeout(SESSION_DEADLINE,async{
            verify_peer(&self.stream,self.uid)?;
            control::send(&mut self.stream,&answer).await
        }).await.map_err(|_|ControlError::Timeout).and_then(|r|r);
        match result{
            Ok(())=>{self.next=self.next.checked_add(1).ok_or(ControlError::Invalid)?;Ok(())},
            Err(e)=>{self.closed=true;Err(e)},
        }
    }
}
