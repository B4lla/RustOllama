//! Shared platform-specific shutdown signal registration.
use std::io;

// Register OS handlers before spawning the worker or waiting for the start byte.
// A SIGTERM delivered to the Unix supervisor follows the same drain path as SIGINT.
#[cfg(unix)]
pub(crate) struct StopSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}
#[cfg(unix)]
impl StopSignals {
    pub(crate) fn register() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }
    pub(crate) async fn wait(&mut self) {
        tokio::select! { _ = self.interrupt.recv() => {}, _ = self.terminate.recv() => {} }
    }
}
#[cfg(windows)]
pub(crate) struct StopSignals {
    interrupt: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
}
#[cfg(windows)]
impl StopSignals {
    pub(crate) fn register() -> io::Result<Self> {
        Ok(Self {
            interrupt: tokio::signal::windows::ctrl_c()?,
            ctrl_break: tokio::signal::windows::ctrl_break()?,
        })
    }
    pub(crate) async fn wait(&mut self) {
        tokio::select! { _ = self.interrupt.recv() => {}, _ = self.ctrl_break.recv() => {} }
    }
}
#[cfg(not(any(unix, windows)))]
pub(crate) struct StopSignals;
#[cfg(not(any(unix, windows)))]
impl StopSignals {
    pub(crate) fn register() -> io::Result<Self> {
        Err(io::Error::other("daemon signals unsupported"))
    }
    pub(crate) async fn wait(&mut self) {}
}

impl StopSignals {
    /// Check once without a polling loop or an artificial delay. Registration
    /// is retained across the startup work; only a ready signal is consumed.
    pub(crate) async fn stop_pending(&mut self) -> bool {
        tokio::select! {
            biased;
            _ = self.wait() => true,
            _ = std::future::ready(()) => false,
        }
    }
}
