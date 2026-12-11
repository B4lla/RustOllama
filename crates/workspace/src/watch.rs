//! Bounded bridge from a host-owned native watcher callback to F04.
//! Notifications are hints only: no path, content, authority or I/O in callbacks.
use crate::{Error, Result};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    time::Duration,
};

const IDLE: u8 = 0;
const CHANGE: u8 = 1;
const OVERFLOW: u8 = 2;
const CLOSED: u8 = 3;

/// One wake slot shared by all registrations of one host event loop.
/// The owner must drain session hints after each wake and before sleeping.
pub struct WatchWake {
    tx: SyncSender<()>,
    rx: Receiver<()>,
}

impl Default for WatchWake {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchWake {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        Self { tx, rx }
    }

    /// Wait without scanning disk. False means timeout, not a filesystem event.
    /// The host controls the timeout (e.g. next poll deadline or shutdown check).
    pub fn wait_timeout(&self, timeout: Duration) -> Result<bool> {
        match self.rx.recv_timeout(timeout) {
            Ok(()) => Ok(true),
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => Err(Error::Unsupported),
        }
    }

    pub(crate) fn registration(&self) -> (WatchInbox, WatchSignal) {
        let state = Arc::new(AtomicU8::new(IDLE));
        (
            WatchInbox {
                state: state.clone(),
            },
            WatchSignal {
                state,
                wake: self.tx.clone(),
            },
        )
    }
}

/// A callback capability for a single session registration, not a project ID.
/// Clones become invalid when that registration is disabled or closed.
#[derive(Clone)]
pub struct WatchSignal {
    state: Arc<AtomicU8>,
    wake: SyncSender<()>,
}

impl WatchSignal {
    /// Nonblocking coalescing; overflow dominates ordinary changes.
    /// Do not forward event paths or errors from an untrusted watcher.
    pub fn notify(&self, overflow: bool) -> Result<()> {
        let next = if overflow { OVERFLOW } else { CHANGE };
        loop {
            let previous = self.state.load(Ordering::Acquire);
            if previous == CLOSED {
                return Err(Error::Conflict);
            }
            if previous >= next {
                return Ok(());
            }
            if self
                .state
                .compare_exchange_weak(previous, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                // Full already means the host has a pending wake. A signal
                // racing with close may leave a harmless extra wake token.
                return match self.wake.try_send(()) {
                    Ok(()) | Err(TrySendError::Full(())) => Ok(()),
                    Err(TrySendError::Disconnected(())) => Err(Error::Unsupported),
                };
            }
        }
    }
}

pub(crate) struct WatchInbox {
    state: Arc<AtomicU8>,
}

impl WatchInbox {
    /// Only the session owner drains, so the registration cannot be closed
    /// concurrently here. A callback arriving after the swap sets a new hint.
    pub(crate) fn take(&self) -> Option<bool> {
        match self.state.swap(IDLE, Ordering::AcqRel) {
            CHANGE => Some(false),
            OVERFLOW => Some(true),
            _ => None,
        }
    }
}

impl Drop for WatchInbox {
    fn drop(&mut self) {
        self.state.store(CLOSED, Ordering::Release);
    }
}
