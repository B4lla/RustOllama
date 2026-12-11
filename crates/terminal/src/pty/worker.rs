//! Single-owner controller for the manual PTY laboratory.
//! A view/receipt consumer never receives command or process authority.
use super::{
    CloseBudget, CloseReport, Error, MAX_INPUT, ManualPtySpec, OutputView, ReaderState, Session,
    Size, Status, close_session,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

/// At most eight waiting controls plus one in flight per worker.
/// Each accepted input is an exact-sized copy of at most 16 KiB.
pub const QUEUE_LIMIT: usize = 8;
const STATUS_INTERVAL: Duration = Duration::from_millis(25);
const STARTUP_GRACE: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Requested,
    ChildExited,
    StatusFailed,
    StartupUnconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// Close won before the worker committed to opening the PTY.
    NotOpened,
    /// An open attempt failed; this is not a verified cleanup receipt.
    OpenFailed(Error),
    Closed {
        reason: CloseReason,
        report: CloseReport,
    },
    /// Unexpected worker exit without a native cleanup receipt.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Active(Status),
    /// Rejects new controls; one already taken by the worker may finish.
    Closing,
    Finished(Completion),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlResult {
    Applied,
    /// A native write may have consumed a prefix. Never blindly retry it.
    Failed(Error),
    /// Accepted into the queue, but never issued to native I/O.
    Discarded,
}

pub struct Receipt {
    rx: mpsc::Receiver<ControlResult>,
    cached: Option<ControlResult>,
}

impl Receipt {
    /// None means pending, not applied. Disconnection means unconfirmed.
    pub fn poll(&mut self) -> Result<Option<ControlResult>, Error> {
        if self.cached.is_none() {
            match self.rx.try_recv() {
                Ok(result) => self.cached = Some(result),
                Err(mpsc::TryRecvError::Empty) => (),
                Err(mpsc::TryRecvError::Disconnected) => return Err(Error::Io),
            }
        }
        Ok(self.cached)
    }
}

enum Control {
    Input(Box<[u8]>),
    Interrupt,
    Resize(Size),
}

struct Pending {
    control: Control,
    reply: mpsc::SyncSender<ControlResult>,
}

#[derive(Clone)]
pub struct Monitor(Arc<Shared>);

impl Monitor {
    /// A snapshot of worker state; never waits for a native operation.
    pub fn phase(&self) -> Result<Phase, Error> {
        Ok(self.0.state.lock().map_err(|_| Error::Io)?.phase)
    }

    /// The caller can stop fetching pages while hidden and resume by cursor.
    /// This capability cannot start, write, resize or close a terminal.
    /// It stays available through close to read retained final output.
    pub fn output_view(&self) -> Result<Option<OutputView>, Error> {
        Ok(self.0.state.lock().map_err(|_| Error::Io)?.view.clone())
    }
}

/// Sole controller for one reviewed manual session. Drop requests
/// best-effort close, without waiting. Retain the monitor for evidence.
pub struct Worker(Arc<Shared>);

impl Worker {
    /// Launch on a dedicated worker. Construct a ManualPtySpec (which
    /// hashes the binary) and review it before calling this method.
    pub fn launch(
        spec: ManualPtySpec,
        reviewed: [u8; 32],
        confirmed: bool,
        budget: CloseBudget,
    ) -> Result<Self, Error> {
        reject_unreviewed(&spec, reviewed, confirmed)?;
        let shared = Arc::new(Shared::new());
        let task = Arc::clone(&shared);
        thread::Builder::new()
            .name("rust-ai-pty-owner".into())
            .spawn(move || {
                let _guard = WorkerGuard(&task);
                run(&task, spec, reviewed, budget);
            })
            .map_err(|_| Error::Io)?;
        Ok(Self(shared))
    }

    pub fn monitor(&self) -> Monitor {
        Monitor(Arc::clone(&self.0))
    }

    /// Queue bytes from a human UI, not from model/tool output.
    /// Error::Busy means nothing was queued; accepted is not applied.
    pub fn input(&self, bytes: &[u8]) -> Result<Receipt, Error> {
        if bytes.is_empty() || bytes.len() > MAX_INPUT {
            return Err(Error::Invalid);
        }
        self.0.enqueue(Control::Input(bytes.into()))
    }

    /// ETX input, not a proof of signal handling.
    pub fn interrupt(&self) -> Result<Receipt, Error> {
        self.0.enqueue(Control::Interrupt)
    }

    pub fn resize(&self, size: Size) -> Result<Receipt, Error> {
        size.native()?;
        self.0.enqueue(Control::Resize(size))
    }

    /// Priority over all queued controls, even if the queue is full.
    /// Does not interrupt native open, writes, resize or disposal in flight.
    pub fn close(&self) -> Result<(), Error> {
        self.0.begin_close().map(|_| ())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

struct Queue {
    phase: Phase,
    view: Option<OutputView>,
    pending: VecDeque<Pending>,
}

struct Shared {
    state: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn new() -> Self {
        Self {
            state: Mutex::new(Queue {
                phase: Phase::Opening,
                view: None,
                pending: VecDeque::with_capacity(QUEUE_LIMIT),
            }),
            wake: Condvar::new(),
        }
    }

    fn enqueue(&self, control: Control) -> Result<Receipt, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Io)?;
        match state.phase {
            Phase::Active(Status { exit: None, .. }) => {}
            Phase::Opening => return Err(Error::Busy),
            _ => return Err(Error::Closed),
        }
        if state.pending.len() >= QUEUE_LIMIT {
            return Err(Error::Busy);
        }
        let (reply, rx) = mpsc::sync_channel(1);
        state.pending.push_back(Pending { control, reply });
        self.wake.notify_one();
        Ok(Receipt { rx, cached: None })
    }

    /// Return true if there was already an explicit close or a finish.
    fn begin_close(&self) -> Result<bool, Error> {
        let pending = {
            let mut state = self.state.lock().map_err(|_| Error::Io)?;
            if matches!(state.phase, Phase::Closing | Phase::Finished(_)) {
                return Ok(true);
            }
            state.phase = Phase::Closing;
            self.wake.notify_one();
            std::mem::take(&mut state.pending)
        };
        discard(pending);
        Ok(false)
    }

    fn finish(&self, result: Completion) {
        let pending = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if matches!(state.phase, Phase::Finished(_)) {
                return;
            }
            state.phase = Phase::Finished(result);
            std::mem::take(&mut state.pending)
        };
        discard(pending);
    }

    fn next(&self, observed: Status, ready: bool, startup_expired: bool) -> Result<Next, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Io)?;
        if state.phase == Phase::Closing {
            return Ok(Next::Stop(CloseReason::Requested));
        }
        let stopped = if observed.exit.is_some() {
            Some(CloseReason::ChildExited)
        } else if !ready && (startup_expired || observed.reader != ReaderState::Reading) {
            Some(CloseReason::StartupUnconfirmed)
        } else {
            None
        };
        if let Some(reason) = stopped {
            state.phase = Phase::Closing;
            let pending = std::mem::take(&mut state.pending);
            drop(state);
            discard(pending);
            return Ok(Next::Stop(reason));
        }
        if ready {
            state.phase = Phase::Active(observed);
        }
        if state.pending.is_empty() {
            let (after_wait, _) = self
                .wake
                .wait_timeout(state, STATUS_INTERVAL)
                .map_err(|_| Error::Io)?;
            state = after_wait;
        }
        if state.phase == Phase::Closing {
            return Ok(Next::Stop(CloseReason::Requested));
        }
        Ok(state.pending.pop_front().map_or(Next::Poll, Next::Apply))
    }
}

enum Next {
    Poll,
    Apply(Pending),
    Stop(CloseReason),
}

fn discard(pending: VecDeque<Pending>) {
    for command in pending {
        let _ = command.reply.try_send(ControlResult::Discarded);
    }
}

struct WorkerGuard<'a>(&'a Shared);

impl Drop for WorkerGuard<'_> {
    fn drop(&mut self) {
        self.0.finish(Completion::Lost);
    }
}

fn reject_unreviewed(
    spec: &ManualPtySpec,
    reviewed: [u8; 32],
    confirmed: bool,
) -> Result<(), Error> {
    if !confirmed {
        return Err(Error::Denied);
    }
    if spec.review_sha256() != reviewed {
        return Err(Error::Changed);
    }
    Ok(())
}

fn run(shared: &Shared, spec: ManualPtySpec, reviewed: [u8; 32], budget: CloseBudget) {
    match shared.state.lock().map(|state| state.phase) {
        Ok(Phase::Closing) => {
            shared.finish(Completion::NotOpened);
            return;
        }
        Ok(Phase::Opening) => {}
        _ => return,
    }
    let mut session = match Session::open(spec, reviewed, true) {
        Ok(session) => session,
        Err(error) => {
            shared.finish(Completion::OpenFailed(error));
            return;
        }
    };
    if let Ok(mut state) = shared.state.lock() {
        state.view = Some(session.output_view());
    }
    let startup_deadline = Instant::now() + STARTUP_GRACE;
    let reason = loop {
        match session.poll().and_then(|status| {
            shared.next(
                status,
                session.ready_for_controls()?,
                Instant::now() >= startup_deadline,
            )
        }) {
            Ok(Next::Poll) => {}
            Ok(Next::Stop(reason)) => break reason,
            Err(_) => {
                let already_requested = shared.begin_close().unwrap_or(false);
                break if already_requested {
                    CloseReason::Requested
                } else {
                    CloseReason::StatusFailed
                };
            }
            Ok(Next::Apply(Pending { control, reply })) => {
                let result = match control {
                    Control::Input(bytes) => session.write_input(&bytes),
                    Control::Interrupt => session.interrupt_input(),
                    Control::Resize(size) => session.resize(size),
                };
                let _ = reply.try_send(
                    result.map_or_else(ControlResult::Failed, |()| ControlResult::Applied),
                );
            }
        }
    };
    let report = close_session(session, budget.0);
    shared.finish(Completion::Closed { reason, report });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Exit;
    use super::*;

    const STATUS: Status = Status {
        size: Size { rows: 24, cols: 80 },
        exit: None,
        reader: ReaderState::Reading,
        stop_requested: false,
        reader_joined: false,
        io_released: false,
    };

    #[test]
    fn full_queue_never_prevents_close_or_executes_queued_controls() {
        let shared = Shared::new();
        assert!(matches!(
            shared.enqueue(Control::Interrupt),
            Err(Error::Busy)
        ));
        shared.state.lock().unwrap().phase = Phase::Active(STATUS);
        let mut receipts: Vec<_> = (0..QUEUE_LIMIT)
            .map(|_| shared.enqueue(Control::Interrupt).unwrap())
            .collect();
        assert!(matches!(
            shared.enqueue(Control::Interrupt),
            Err(Error::Busy)
        ));
        let Next::Apply(in_flight) = shared.next(STATUS, true, false).unwrap() else {
            panic!("expected first control")
        };
        assert_eq!(receipts[0].poll().unwrap(), None);
        receipts.push(shared.enqueue(Control::Interrupt).unwrap());
        assert_eq!(shared.begin_close(), Ok(false));
        assert_eq!(shared.begin_close(), Ok(true));
        assert!(matches!(
            shared.next(STATUS, true, false).unwrap(),
            Next::Stop(CloseReason::Requested)
        ));
        assert!(matches!(
            shared.enqueue(Control::Interrupt),
            Err(Error::Closed)
        ));
        assert_eq!(receipts[0].poll().unwrap(), None);
        assert!(in_flight.reply.try_send(ControlResult::Applied).is_ok());
        assert_eq!(receipts[0].poll().unwrap(), Some(ControlResult::Applied));
        for receipt in &mut receipts[1..] {
            assert_eq!(receipt.poll().unwrap(), Some(ControlResult::Discarded));
            assert_eq!(receipt.poll().unwrap(), Some(ControlResult::Discarded));
        }
    }

    #[test]
    fn exit_discards_queued_input_before_native_io() {
        let shared = Shared::new();
        shared.state.lock().unwrap().phase = Phase::Active(STATUS);
        let mut receipt = shared.enqueue(Control::Interrupt).unwrap();
        let exited = Status {
            exit: Some(Exit {
                code: 0,
                signalled: false,
                success: true,
            }),
            ..STATUS
        };
        assert!(matches!(
            shared.next(exited, true, false).unwrap(),
            Next::Stop(CloseReason::ChildExited)
        ));
        assert_eq!(receipt.poll().unwrap(), Some(ControlResult::Discarded));
    }

    #[test]
    fn opening_waits_for_handshake_and_fails_closed_if_unconfirmed() {
        let shared = Shared::new();
        assert!(matches!(
            shared.next(STATUS, false, false).unwrap(),
            Next::Poll
        ));
        assert_eq!(shared.state.lock().unwrap().phase, Phase::Opening);
        assert!(matches!(
            shared.enqueue(Control::Interrupt),
            Err(Error::Busy)
        ));
        assert!(matches!(
            shared.next(STATUS, false, true).unwrap(),
            Next::Stop(CloseReason::StartupUnconfirmed)
        ));
        assert!(matches!(
            shared.enqueue(Control::Interrupt),
            Err(Error::Closed)
        ));
    }

    #[test]
    fn close_before_open_never_enters_native_launch() {
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("not-a-real-executable.exe");
        std::fs::write(&executable, b"fixture").unwrap();
        let spec = ManualPtySpec::new(
            &executable,
            dir.path(),
            vec![],
            Sha256::digest(b"fixture").into(),
            STATUS.size,
            64,
        )
        .unwrap();
        let review = spec.review_sha256();
        // An open attempt would fail revalidation after the removal.
        std::fs::remove_file(executable).unwrap();
        let shared = Shared::new();
        assert_eq!(shared.begin_close(), Ok(false));
        run(
            &shared,
            spec,
            review,
            CloseBudget::new(Duration::from_secs(1)).unwrap(),
        );
        let state = shared.state.lock().unwrap();
        assert_eq!(state.phase, Phase::Finished(Completion::NotOpened));
        assert!(state.view.is_none());
    }

    #[test]
    fn unexpected_worker_exit_is_not_confirmed_close() {
        let shared = Shared::new();
        let guard = WorkerGuard(&shared);
        drop(guard);
        shared.finish(Completion::NotOpened);
        assert_eq!(
            shared.state.lock().unwrap().phase,
            Phase::Finished(Completion::Lost)
        );
    }
}
