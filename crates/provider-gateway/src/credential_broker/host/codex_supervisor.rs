//! Principal-local handoff between the registered broker flight and the
//! daemon's actual Codex process driver. A one-shot mailbox never starts a
//! second process, does not own OAuth secrets, and cannot invent a terminal.
//! The caller runs the driver alongside RegisteredRun::collect_native.
use super::{Error, RegisteredCollector, StopSignal};
use crate::credential_broker::{Grant, Hash, native_adapter::{self, CodexPermit},
    supervised::{self, Control, LaunchError, NativeSupervisor, Observation}};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

/// One command, one receiver, one exact terminal. Keep inside the
/// authenticated daemon; never serialize or send to an untrusted worker.
pub struct CodexWork {
    permit: CodexPermit,
    text: String,
    terminal: TerminalPublisher,
}
impl CodexWork {
    pub fn into_parts(self) -> (CodexPermit, String, TerminalPublisher) {
        (self.permit, self.text, self.terminal)
    }
}

/// Linear completion endpoint. The principal process driver must derive
/// terminal evidence from the actual pinned protocol, usage ledger, exit
/// and reconciliation. The broker independently verifies the fields.
/// Dropping it closes the collector with Recovery; never fabricates success.
pub struct TerminalPublisher {
    sender: oneshot::Sender<Observation>,
    grant: Grant,
    handle: Hash,
    session: Hash,
    request_sha256: Hash,
}
impl TerminalPublisher {
    pub fn session(&self) -> Hash { self.session }
    pub fn request_digest(&self) -> Hash { self.request_sha256 }
    pub fn publish(self, terminal: native_adapter::Terminal) -> Result<(), Error> {
        if terminal.session != self.session || terminal.request_sha256 != self.request_sha256 {
            return Err(Error::Recovery);
        }
        self.sender.send(Observation {
            grant: self.grant, handle: self.handle,
            terminal: supervised::Terminal::Native(terminal),
        }).map_err(|_| Error::Recovery)
    }
}

/// NativeSupervisor implementation for handing one authorized turn to the
/// actual App Server owner. Receiving a work item is not proof of launch;
/// the process driver must reserve_brokered, bootstrap and attach it.
pub struct CodexSupervisor {
    launch: Option<oneshot::Sender<CodexWork>>,
    terminal_sender: Option<oneshot::Sender<Observation>>,
    terminal_receiver: oneshot::Receiver<Observation>,
    signal: Option<StopSignal>,
    exact: Option<(Grant, Hash)>,
    collected: bool,
}
impl CodexSupervisor {
    pub fn pair() -> (Self, oneshot::Receiver<CodexWork>) {
        let (launch, receiver) = oneshot::channel();
        let (terminal_sender, terminal_receiver) = oneshot::channel();
        (Self { launch: Some(launch), terminal_sender: Some(terminal_sender),
            terminal_receiver, signal: None, exact: None, collected: false }, receiver)
    }
}
fn handle_for(grant: &Grant, prepared: &native_adapter::Prepared) -> Hash {
    let mut h = Sha256::new();
    h.update(b"rust-ai/codex-native-supervisor/v1");
    h.update(grant.broker_epoch);
    h.update(grant.incarnation.to_le_bytes());
    h.update(grant.id.to_le_bytes());
    h.update(grant.nonce);
    h.update(prepared.session());
    h.update(prepared.request_sha256());
    h.finalize().into()
}
impl NativeSupervisor for CodexSupervisor {
    fn surface(&self) -> native_adapter::Surface { native_adapter::Surface::CodexAppServer }
    fn launch(&mut self, grant: &Grant, prepared: &native_adapter::Prepared,
        request: &[u8], control: Control) -> Result<Hash, LaunchError> {
        if self.exact.is_some() || prepared.surface() != self.surface() {
            return Err(LaunchError::Uncertain);
        }
        let text = std::str::from_utf8(request).map_err(|_| LaunchError::Unavailable)?;
        let digest: Hash = Sha256::digest(request).into();
        if text.is_empty() || digest != prepared.request_sha256()
            || control.native_grant() != Some(*grant) {
            return Err(LaunchError::Uncertain);
        }
        let handle = handle_for(grant, prepared);
        let signal = StopSignal::new(*grant, handle, control.stop_sender())
            .map_err(|_| LaunchError::Uncertain)?;
        let permit = prepared.take_codex_permit(control).map_err(|_| LaunchError::Uncertain)?;
        let launch = self.launch.take().ok_or(LaunchError::Uncertain)?;
        let sender = self.terminal_sender.take().ok_or(LaunchError::Uncertain)?;
        self.signal = Some(signal);
        self.exact = Some((*grant, handle));
        launch.send(CodexWork { permit, text: text.to_owned(),
            terminal: TerminalPublisher { sender, grant: *grant, handle,
                session: prepared.session(), request_sha256: digest },
        }).map_err(|_| LaunchError::Unavailable)?;
        Ok(handle)
    }
}
impl RegisteredCollector for CodexSupervisor {
    async fn collect_terminal(&mut self, grant: Grant, handle: Hash) -> Result<Observation, Error> {
        if self.exact != Some((grant, handle)) || self.collected {
            return Err(Error::Recovery);
        }
        // Poll the same receiver by reference: a timed-out wait must not
        // consume the only result or the physical owner.
        let result = (&mut self.terminal_receiver).await;
        self.collected = true;
        result.map_err(|_| Error::Recovery)
    }
    fn stop_signal(&self) -> Result<StopSignal, Error> {
        self.signal.clone().ok_or(Error::StopFailed)
    }
}
