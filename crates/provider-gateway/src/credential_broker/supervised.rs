//! Split-phase local supervision. Launch callbacks must register the exact
//! grant with a trusted supervisor and return promptly; they MUST NOT wait
//! for network/process completion. The supervisor owns the actual execution,
//! process tree, deadlines, cancellation, private credential lifetime and
//! terminal observations. No default process/network implementation.
//! Neither ticket nor observations are worker-facing or serializable.
use super::{Grant, Hash, Outcome, connector_adapter, git_adapter, native_adapter};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    Uncertain,
    Unavailable,
}

/// A launch returns only a fresh local supervisor handle. A failed launch
/// is ambiguous; even Unavailable is not proof of no side effects.
pub trait GitSupervisor {
    fn launch(
        &mut self,
        grant: &Grant,
        prepared: &git_adapter::Prepared,
        control: Control,
    ) -> Result<Hash, LaunchError>;
}
/// Separate mutation supervisor; no fallback to the read-only adapter.
pub trait PushSupervisor {
    fn launch(
        &mut self,
        grant: &Grant,
        prepared: &git_adapter::PreparedPush,
        control: Control,
    ) -> Result<Hash, LaunchError>;
}
/// Vault-backed HTTPS clone/fetch. Separate from an already logged-in
/// local Git mechanism. The borrowed secret is available only within
/// the persisted Use intent; never pass it in argv, env, logs or IPC.
/// The principal must own a private, scoped, one-shot delivery mechanism
/// and include every temporary copy in physical cleanup/recovery.
pub trait VaultGitSupervisor {
    /// Physical supervisors that create temporary files return the exact
    /// non-secret inventory before the Use journal is persisted. An
    /// in-memory adapter with no filesystem credential copy may omit it.
    fn recovery_inventory(&self, _grant: &Grant, _prepared: &git_adapter::Prepared)
        -> Result<Option<super::recovery::LinuxGitInventory>, LaunchError>
    { Ok(None) }

    fn launch_with_secret(
        &mut self,
        grant: &Grant,
        prepared: &git_adapter::Prepared,
        secret: &[u8],
        control: Control,
    ) -> Result<Hash, LaunchError>;
}
/// Mutation remains a separately reviewed path with the exact push lease.
/// No fallback to a local session, API call, or another credential.
pub trait VaultPushSupervisor {
    fn launch_with_secret(
        &mut self,
        grant: &Grant,
        prepared: &git_adapter::PreparedPush,
        secret: &[u8],
        control: Control,
    ) -> Result<Hash, LaunchError>;
}
pub trait ConnectorSupervisor {
    /// Secret is borrowed for local launch only. The supervisor must never
    /// place it in arguments, environment, logs, SQLite or worker messages.
    fn launch(
        &mut self,
        grant: &Grant,
        prepared: &connector_adapter::Prepared,
        secret: &[u8],
        control: Control,
    ) -> Result<Hash, LaunchError>;
}
pub trait NativeSupervisor {
    fn surface(&self) -> native_adapter::Surface;
    fn launch(
        &mut self,
        grant: &Grant,
        prepared: &native_adapter::Prepared,
        reviewed_request: &[u8],
        control: Control,
    ) -> Result<Hash, LaunchError>;
}

/// Why the local execution must stop. Neither reason proves cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Requested,
    Deadline,
}

/// Actual local cancellation channel and independent monotonic deadline.
/// The absolute deadline is still checked by the authenticated host.
pub struct Control {
    deadline_ms: u64,
    deadline: std::time::Instant,
    receiver: watch::Receiver<bool>,
    registered: Option<watch::Receiver<bool>>,
}
impl Control {
    /// Additional observation of the original authority, without renewing
    /// either the absolute or monotonic deadline.
    pub(super) fn fork(&self) -> Self {
        Self { deadline_ms: self.deadline_ms, deadline: self.deadline,
            receiver: self.receiver.clone(), registered: self.registered.clone() }
    }

    pub(super) fn bind_registered(mut self, stop: watch::Receiver<bool>) -> Self {
        self.registered = Some(stop);
        self
    }

    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn stop_reason(&self) -> Option<StopReason> {
        if *self.receiver.borrow() || self.receiver.has_changed().is_err()
            || self.registered.as_ref().is_some_and(|r| *r.borrow() || r.has_changed().is_err()) {
            Some(StopReason::Requested)
        } else if std::time::Instant::now() >= self.deadline {
            Some(StopReason::Deadline)
        } else {
            None
        }
    }
    pub fn stop_requested(&self) -> bool {
        self.stop_reason().is_some()
    }

    /// Cancellation-safe wait, independent of maintenance ticks or wall-clock
    /// rollback. A forward wall-clock change is still handled by the host.
    pub async fn wait_reason(&mut self) -> StopReason {
        loop {
            if let Some(reason) = self.stop_reason() {
                return reason;
            }
            tokio::select! {
                biased;
                _ = self.receiver.changed() => {},
                _ = async {
                    match self.registered.as_mut() {
                        Some(r) => { let _ = r.changed().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {},
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(self.deadline)) => {},
            }
        }
    }
    pub async fn stopped(&mut self) {
        let _ = self.wait_reason().await;
    }

    /// Race a cancellation-safe observation (e.g. Child::wait on a borrowed
    /// child) against the stop signal. The caller retains the effect handle
    /// and MUST perform bounded stop/kill/reap and verify cleanup on Err.
    /// Dropping an observation future is not cancellation of the effect.
    /// No result may be published on this basis alone.
    pub async fn observe<F: std::future::Future>(
        &mut self,
        observation: F,
    ) -> Result<F::Output, StopReason> {
        if let Some(reason) = self.stop_reason() {
            return Err(reason);
        }
        let output = tokio::select! {
            biased;
            reason = self.wait_reason() => return Err(reason),
            output = observation => output,
        };
        match self.stop_reason() {
            Some(reason) => Err(reason),
            None => Ok(output),
        }
    }
}

pub(super) struct StopSource {
    sender: watch::Sender<bool>,
    deadline: std::time::Instant,
    armed: bool,
}
impl StopSource {
    pub(super) fn pair(now_ms: u64, deadline_ms: u64) -> (Self, Control) {
        let now = std::time::Instant::now();
        let deadline = now
            .checked_add(std::time::Duration::from_millis(
                deadline_ms.saturating_sub(now_ms),
            ))
            .unwrap_or(now);
        let (sender, receiver) = watch::channel(false);
        (
            Self { sender, deadline, armed: true },
            Control {
                deadline_ms,
                deadline,
                receiver,
                registered: None,
            },
        )
    }
    pub(super) fn request(&self) {
        self.sender.send_replace(true);
    }
    pub(super) fn expired(&self) -> bool {
        std::time::Instant::now() >= self.deadline
    }
    pub(super) fn requested(&self) -> bool {
        *self.sender.borrow()
    }

    /// Only after successful durable closure of the exact accepted
    /// terminal. Do not send a false cancellation to a registered
    /// supervisor that shares this channel. All other drops stop.
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}
impl Drop for StopSource {
    fn drop(&mut self) {
        if self.armed {
            self.request();
        }
    }
}

/// A cancelled or failed durable write must request a stop even if the
/// caller never returns to the host. Normal successful writes disarm this
/// guard without extending the original deadline.
pub(super) struct StopOnFailure<'a>(pub(super) Option<&'a StopSource>);
impl Drop for StopOnFailure<'_> {
    fn drop(&mut self) {
        if let Some(source) = self.0 {
            source.request();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Git,
    Connector,
    Native,
}

/// Linear local ticket, not a bearer grant. No Clone, Debug or Serialize.
/// Dropping it does not cancel the effect or clear the durable hold.
pub struct Ticket {
    pub(super) grant: Grant,
    pub(super) handle: Hash,
    pub(super) kind: Kind,
    pub(super) deadline_ms: u64,
}
impl Ticket {
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
}

pub enum Terminal {
    Git {
        outcome: Outcome,
        effects_resolved: bool,
    },
    Push(git_adapter::PushTerminal),
    Connector {
        outcome: Outcome,
        effects_resolved: bool,
        zero_additional_cost: bool,
    },
    Native(native_adapter::Terminal),
}

/// Trusted local supervisor event; never accept from an IPC worker or model.
pub struct Observation {
    pub grant: Grant,
    pub handle: Hash,
    pub terminal: Terminal,
}

pub(super) enum Expected {
    Git,
    Push(git_adapter::PreparedPush),
    Connector,
    Native(native_adapter::Prepared),
}
impl Expected {
    pub(super) fn kind(&self) -> Kind {
        match self {
            Self::Git | Self::Push(_) => Kind::Git,
            Self::Connector => Kind::Connector,
            Self::Native(_) => Kind::Native,
        }
    }
}

pub(super) struct Flight {
    pub grant: Grant,
    pub handle: Hash,
    pub deadline_ms: u64,
    pub expected: Expected,
    pub stop: StopSource,
}
impl Flight {
    pub(super) fn ticket(&self) -> Ticket {
        Ticket {
            grant: self.grant,
            handle: self.handle,
            kind: self.expected.kind(),
            deadline_ms: self.deadline_ms,
        }
    }
    pub(super) fn matches(&self, ticket: &Ticket, event: &Observation) -> bool {
        self.grant == ticket.grant
            && self.grant == event.grant
            && self.handle == ticket.handle
            && self.handle == event.handle
            && self.expected.kind() == ticket.kind
            && self.deadline_ms == ticket.deadline_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future, time::Duration};

    #[tokio::test]
    async fn deadline_wakes_without_maintenance() {
        let (_source, mut control) = StopSource::pair(10, 11);
        let result = tokio::time::timeout(Duration::from_secs(2), control.wait_reason()).await;
        assert_eq!(result.ok(), Some(StopReason::Deadline));
        assert!(control.stop_requested());
    }

    #[tokio::test]
    async fn revoked_before_ready_observation_wins() {
        let (source, mut control) = StopSource::pair(0, 60_000);
        source.request();
        assert_eq!(
            control.observe(future::ready(1)).await,
            Err(StopReason::Requested)
        );
    }

    #[tokio::test]
    async fn channel_close_wakes_pending_observation() {
        let (source, mut control) = StopSource::pair(0, 60_000);
        let wait = async {
            drop(source);
        };
        let (result, ()) = tokio::join!(control.observe(future::pending::<()>()), wait);
        assert_eq!(result, Err(StopReason::Requested));
    }

    #[tokio::test]
    async fn result_cannot_win_after_deadline() {
        let (source, mut control) = StopSource::pair(100, 100);
        assert!(source.expired());
        assert_eq!(
            control.observe(future::ready(1)).await,
            Err(StopReason::Deadline)
        );
    }

    #[tokio::test]
    async fn observation_before_deadline_is_not_a_stop() {
        let (_source, mut control) = StopSource::pair(10, 60_010);
        assert_eq!(control.observe(future::ready(7)).await, Ok(7));
    }

    #[test]
    fn successful_durable_close_does_not_stop_shared_channel() {
        let (mut source, control) = StopSource::pair(0, 60_000);
        // Model the physical supervisor's retained stop sender.
        let registered = source.sender.clone();
        source.disarm();
        drop(source);
        assert!(!*registered.borrow());
        assert!(!control.stop_requested());
        registered.send_replace(true);
        assert!(control.stop_requested());
    }

    #[test]
    fn failed_write_guard_stops_but_disarmed_guard_does_not() {
        let (source, control) = StopSource::pair(0, 60_000);
        let mut guard = StopOnFailure(Some(&source));
        guard.0 = None;
        drop(guard);
        assert!(!control.stop_requested());
        drop(StopOnFailure(Some(&source)));
        assert_eq!(control.stop_reason(), Some(StopReason::Requested));
    }
}
