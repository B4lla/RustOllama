//! Host-owned LSP transport. No executable selection or authorization here.
//! The caller launches an authorized process with piped stdin/stdout and
//! stderr drained or redirected. This adapter owns only the direct child.
use super::{
    Error, Language, LspClient, LspReply, LspState, ProjectSession, Result, digest,
    language_for_path, read_lsp_frame, write_lsp_frame,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{self, BufReader},
    path::Path,
    process::Child,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};

const MAX_DEADLINE: Duration = Duration::from_secs(30);

fn check_deadline(timeout: Duration) -> Result<()> {
    if timeout.is_zero() || timeout > MAX_DEADLINE {
        return Err(Error::Limit);
    }
    Ok(())
}
fn disconnected() -> Error {
    Error::Io(io::Error::from(io::ErrorKind::BrokenPipe))
}
fn deadline() -> Error {
    Error::Io(io::Error::from(io::ErrorKind::TimedOut))
}

/// send and receive must respect the supplied deadline. A send failure
/// invalidates the session because the peer may have received partial data.
pub trait LspTransport {
    fn send(&mut self, message: &Value, timeout: Duration) -> Result<()>;
    fn receive(&mut self, timeout: Duration) -> Result<Option<Value>>;
    fn abort(&mut self);
}
type WriteJob = (Value, SyncSender<Result<()>>);

pub struct ChildLspTransport {
    child: Option<Child>,
    writes: Option<SyncSender<WriteJob>>,
    reads: Option<Receiver<Result<Value>>>,
}

impl ChildLspTransport {
    /// Attach only an already-authorized child; no PATH lookup or spawn here.
    /// On attachment error the direct child is killed and reaped.
    pub fn attach(mut child: Child) -> Result<Self> {
        let pipes = (child.stdin.take(), child.stdout.take());
        let (Some(mut input), Some(output)) = pipes else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Unsupported);
        };
        // Do not retain an unread stderr pipe. Host must redirect or drain it.
        if child.stderr.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Unsupported);
        }
        let (tx, rx) = mpsc::sync_channel::<WriteJob>(1);
        let (out_tx, out_rx) = mpsc::sync_channel::<Result<Value>>(2);
        let writer = thread::Builder::new()
            .name("lsp-write".into())
            .spawn(move || {
                while let Ok((message, ack)) = rx.recv() {
                    let result = write_lsp_frame(&mut input, &message);
                    let failed = result.is_err();
                    if ack.send(result).is_err() || failed {
                        break;
                    }
                }
            });
        if let Err(e) = writer {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.into());
        }
        let reader = thread::Builder::new()
            .name("lsp-read".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                loop {
                    let result = read_lsp_frame(&mut reader);
                    let failed = result.is_err();
                    if out_tx.send(result).is_err() || failed {
                        break;
                    }
                }
            });
        if let Err(e) = reader {
            drop(tx);
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.into());
        }
        Ok(Self {
            child: Some(child),
            writes: Some(tx),
            reads: Some(out_rx),
        })
    }

    /// Reap a normally exited direct child without blocking.
    pub fn try_exit(&mut self) -> Result<Option<std::process::ExitStatus>> {
        self.child
            .as_mut()
            .ok_or(Error::Conflict)?
            .try_wait()
            .map_err(Into::into)
    }
}

impl LspTransport for ChildLspTransport {
    fn send(&mut self, message: &Value, timeout: Duration) -> Result<()> {
        check_deadline(timeout)?;
        // Bound before cloning into the worker queue.
        if serde_json::to_vec(message)?.len() > 8 * super::MAX_FILE {
            return Err(Error::Limit);
        }
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let result = self
            .writes
            .as_ref()
            .ok_or_else(disconnected)?
            .try_send((message.clone(), ack_tx));
        if result.is_err() {
            self.abort();
            return Err(disconnected());
        }
        match ack_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.abort();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.abort();
                Err(deadline())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.abort();
                Err(disconnected())
            }
        }
    }

    fn receive(&mut self, timeout: Duration) -> Result<Option<Value>> {
        check_deadline(timeout)?;
        match self
            .reads
            .as_ref()
            .ok_or_else(disconnected)?
            .recv_timeout(timeout)
        {
            Ok(Ok(v)) => Ok(Some(v)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Ok(Err(e)) => {
                self.abort();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.abort();
                Err(disconnected())
            }
        }
    }

    fn abort(&mut self) {
        self.writes.take();
        self.reads.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Do not join blocked I/O threads: inherited pipes in descendants
        // can outlive the direct child. Product supervisor owns process tree.
    }
}
impl Drop for ChildLspTransport {
    fn drop(&mut self) {
        self.abort();
    }
}

fn file_uri(path: &Path) -> Result<String> {
    let raw = path.to_str().ok_or(Error::UnsafePath)?;
    #[cfg(windows)]
    let raw = {
        let raw = raw.strip_prefix(r"\\?\").unwrap_or(raw).replace('\\', "/");
        if raw.as_bytes().get(1) != Some(&b':')
            || raw.as_bytes().get(2) != Some(&b'/')
            || !raw.as_bytes()[0].is_ascii_alphabetic()
        {
            return Err(Error::Unsupported);
        }
        format!("/{raw}")
    };
    #[cfg(not(windows))]
    let raw = raw.to_owned();
    if !raw.starts_with('/') {
        return Err(Error::UnsafePath);
    }
    let mut uri = String::from("file://");
    for (i, b) in raw.bytes().enumerate() {
        let drive = cfg!(windows) && i == 2 && b == b':';
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') || drive {
            uri.push(char::from(b));
        } else {
            write!(&mut uri, "%{b:02X}").map_err(|_| Error::Unsupported)?;
        }
    }
    if uri.len() > 4096 {
        return Err(Error::Limit);
    }
    Ok(uri)
}

fn language_id(path: &str) -> &'static str {
    match language_for_path(path) {
        Language::Rust => "rust",
        Language::Python => "python",
        Language::JavaScript => "javascript",
        Language::TypeScript => "typescript",
        Language::Json => "json",
        Language::Sql => "sql",
        Language::Shell => "shellscript",
        Language::Plain => "plaintext",
    }
}

struct Sent {
    uri: String,
    sha256: String,
}

/// Connect an authorized transport to one concrete ProjectSession. Callers
/// must obtain project/command grants outside this module; the root hash is
/// an identity check, not an authorization grant. Results remain untrusted.
pub struct EditorLsp<T: LspTransport> {
    transport: T,
    client: LspClient,
    root: String,
    sent: BTreeMap<String, Sent>,
    timeout: Duration,
}

impl<T: LspTransport> EditorLsp<T> {
    pub fn start(project: &ProjectSession, transport: T, timeout: Duration) -> Result<Self> {
        check_deadline(timeout)?;
        let root = digest(project.lsp_root().as_os_str().as_encoded_bytes());
        let uri = file_uri(project.lsp_root())?;
        let mut this = Self {
            transport,
            client: LspClient::default(),
            root,
            sent: BTreeMap::new(),
            timeout,
        };
        let msg = this.client.initialize(&uri)?;
        this.send(&msg)?;
        Ok(this)
    }

    fn project(&self, project: &ProjectSession) -> Result<()> {
        if self.root != digest(project.lsp_root().as_os_str().as_encoded_bytes()) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn fail(&mut self) {
        self.client.fail();
        self.sent.clear();
        self.transport.abort();
    }

    fn send(&mut self, msg: &Value) -> Result<()> {
        if let Err(e) = self.transport.send(msg, self.timeout) {
            self.fail();
            return Err(e);
        }
        Ok(())
    }

    pub fn state(&self) -> LspState {
        self.client.state()
    }

    /// Synchronize a currently open local buffer; no arbitrary URI or disk
    /// read from server messages. Recheck the canonical file before sending.
    pub fn sync_buffer(&mut self, project: &ProjectSession, path: &str) -> Result<()> {
        self.project(project)?;
        let view = project.buffer_view(path)?;
        let uri = file_uri(&project.lsp_file(path)?)?;
        let msg = match self.sent.get(path) {
            Some(s) if s.uri != uri => return Err(Error::Conflict),
            Some(s) if s.sha256 == view.text_sha256 => return Ok(()),
            Some(s) => self.client.change(&uri, &s.sha256, view.text)?,
            None => self.client.open(&uri, language_id(path), view.text)?,
        };
        self.send(&msg)?;
        self.sent.insert(
            path.into(),
            Sent {
                uri,
                sha256: view.text_sha256,
            },
        );
        Ok(())
    }

    pub fn query(
        &mut self,
        project: &ProjectSession,
        path: &str,
        method: &str,
        byte: usize,
    ) -> Result<u64> {
        self.project(project)?;
        let view = project.buffer_view(path)?;
        let s = self.sent.get(path).ok_or(Error::Conflict)?;
        if s.sha256 != view.text_sha256 {
            return Err(Error::Conflict);
        }
        let msg = self.client.query(method, &s.uri, &s.sha256, byte)?;
        let id = msg
            .get("id")
            .and_then(Value::as_u64)
            .ok_or(Error::Conflict)?;
        self.send(&msg)?;
        Ok(id)
    }

    pub fn close_buffer(&mut self, project: &ProjectSession, path: &str) -> Result<()> {
        self.project(project)?;
        let s = self.sent.get(path).ok_or(Error::Conflict)?;
        let msg = self.client.close(&s.uri)?;
        self.send(&msg)?;
        self.sent.remove(path);
        Ok(())
    }

    pub fn cancel(&mut self, id: u64) -> Result<()> {
        let msg = self.client.cancel(id)?;
        self.send(&msg)
    }

    /// One bounded poll. A timeout is not a response; host decides when to
    /// cancel/abort an idle request. Automatically reject server requests.
    /// Drop replies for buffers changed locally since their last sync.
    pub fn poll(&mut self, project: &ProjectSession) -> Result<Option<LspReply>> {
        self.project(project)?;
        let value = match self.transport.receive(self.timeout) {
            Ok(Some(v)) => v,
            Ok(None) => return Ok(None),
            Err(e) => {
                self.fail();
                return Err(e);
            }
        };
        let reply = match self.client.receive(value) {
            Ok(r) => r,
            Err(e) => {
                self.fail();
                return Err(e);
            }
        };
        match &reply {
            LspReply::Initialized => {
                let msg = self.client.initialized()?;
                self.send(&msg)?;
            }
            LspReply::RejectServerRequest { response } => self.send(response)?,
            LspReply::Result { id, uri, .. } if !self.current(project, uri) => {
                return Ok(Some(LspReply::Stale { id: *id }));
            }
            LspReply::Diagnostics { uri, .. } if !self.current(project, uri) => {
                return Ok(Some(LspReply::IgnoredNotification));
            }
            LspReply::Shutdown => {
                let msg = self.client.exit()?;
                self.send(&msg)?;
            }
            _ => {}
        }
        if self.client.state() == LspState::Failed {
            self.transport.abort();
        }
        Ok(Some(reply))
    }

    fn current(&self, project: &ProjectSession, uri: &str) -> bool {
        self.sent.iter().any(|(path, s)| {
            s.uri == uri
                && project
                    .buffer_view(path)
                    .is_ok_and(|b| b.text_sha256 == s.sha256)
        })
    }

    pub fn shutdown(&mut self) -> Result<()> {
        let msg = self.client.shutdown()?;
        self.send(&msg)
    }
    pub fn abort(&mut self) {
        self.fail();
    }
}

impl<T: LspTransport> Drop for EditorLsp<T> {
    fn drop(&mut self) {
        self.transport.abort();
    }
}
