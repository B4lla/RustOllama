//! Window-local single-flight diagnostic lifecycle. Only explicit controls issue work.
use crate::{Action, ControlSpec, Locale, Text};
use crate::diagnostic_view::DiagnosticSnapshot;
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase { Idle, Ready, Working, Cancelling, Cancelled, WorkerFailed, Observed }

pub struct DiagnosticRequest {
    revision: u64,
    directory: PathBuf,
    cancelled: Arc<AtomicBool>,
}
pub struct DiagnosticCompletion {
    revision: u64,
    result: Option<DiagnosticSnapshot>,
}
impl DiagnosticRequest {
    pub fn revision(&self) -> u64 { self.revision }
    pub fn run(self) -> DiagnosticCompletion {
        let result = DiagnosticSnapshot::capture(&self.directory, &self.cancelled);
        DiagnosticCompletion { revision: self.revision, result }
    }
}

pub(crate) struct DiagnosticQueue {
    directory: Option<PathBuf>,
    revision: u64,
    phase: Phase,
    pending: Option<DiagnosticRequest>,
    running: Option<(u64, Arc<AtomicBool>)>,
    snapshot: Option<DiagnosticSnapshot>,
}
impl Default for DiagnosticQueue {
    fn default() -> Self {
        Self { directory: None, revision: 0, phase: Phase::Idle,
            pending: None, running: None, snapshot: None }
    }
}
impl Drop for DiagnosticQueue {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.running { cancel.store(true, Ordering::Release); }
    }
}
impl DiagnosticQueue {
    pub(crate) fn configure(&mut self, directory: PathBuf) {
        // Called only during explicit startup argument processing.
        self.directory = Some(directory);
        self.phase = Phase::Ready;
    }
    fn advance(&mut self) -> bool {
        let Some(next) = self.revision.checked_add(1) else { return false; };
        self.revision = next;
        true
    }
    fn supported(&self) -> bool {
        self.directory.is_some() && cfg!(all(feature = "diagnostic-ipc", target_os = "linux"))
    }
    fn refresh_action(&self) -> Option<Action> {
        (self.supported() && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX)
            .then_some(Action::DiagnosticRefresh(self.revision))
    }
    fn cancel_action(&self) -> Option<Action> {
        (self.phase == Phase::Working && (self.pending.is_some() || self.running.is_some()))
            .then_some(Action::DiagnosticCancel(self.revision))
    }
    pub(crate) fn controls(&self) -> Vec<ControlSpec> {
        if self.directory.is_none() { return Vec::new(); }
        vec![
            ControlSpec { id: "diagnostic-refresh", label: Text::DiagnosticRefresh, action: self.refresh_action(), selected: false },
            ControlSpec { id: "diagnostic-cancel", label: Text::DiagnosticCancel, action: self.cancel_action(), selected: false },
        ]
    }
    pub(crate) fn apply(&mut self, action: Action) -> bool {
        if self.refresh_action() == Some(action) {
            let Some(directory) = self.directory.clone() else { return false; };
            if !self.advance() { return false; }
            self.snapshot = None; // never display a previous result as fresh
            self.phase = Phase::Working;
            self.pending = Some(DiagnosticRequest { revision: self.revision, directory,
                cancelled: Arc::new(AtomicBool::new(false)) });
            return true;
        }
        if self.cancel_action() == Some(action) { self.cancel(); return true; }
        false
    }
    fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.phase = Phase::Cancelled;
        } else if let Some((_, flag)) = &self.running {
            flag.store(true, Ordering::Release);
            self.phase = Phase::Cancelling;
        } else { return; }
        self.snapshot = None;
        let _ = self.advance();
    }
    pub(crate) fn leave(&mut self) {
        if self.phase == Phase::Working { self.cancel(); }
        else { let _ = self.advance(); }
    }
    pub(crate) fn ready(&self) -> bool { self.pending.is_some() && self.running.is_none() }
    pub(crate) fn take(&mut self) -> Option<DiagnosticRequest> {
        if !self.ready() { return None; }
        let request = self.pending.take()?;
        self.running = Some((request.revision, Arc::clone(&request.cancelled)));
        Some(request)
    }
    pub(crate) fn complete(&mut self, completion: DiagnosticCompletion) -> bool {
        let Some((revision, flag)) = &self.running else { return false; };
        if *revision != completion.revision { return false; }
        let cancelled = flag.load(Ordering::Acquire) || self.phase == Phase::Cancelling;
        self.running = None;
        self.snapshot = if cancelled { None } else { completion.result };
        self.phase = if self.snapshot.is_some() { Phase::Observed } else { Phase::Cancelled };
        let _ = self.advance();
        true
    }
    pub(crate) fn start_failed(&mut self, revision: u64) -> bool {
        let Some((running, flag)) = &self.running else { return false; };
        if *running != revision { return false; }
        let cancelled = flag.load(Ordering::Acquire);
        self.running = None;
        self.snapshot = None;
        self.phase = if cancelled { Phase::Cancelled } else { Phase::WorkerFailed };
        let _ = self.advance();
        true
    }
    pub(crate) fn failed(&self)->bool{
        use crate::diagnostic_view::{DiagnosticSnapshot,Observation};
        self.phase==Phase::WorkerFailed||matches!(self.snapshot,
            Some(DiagnosticSnapshot::Observed{storage:Observation::Failed(_),..})|
            Some(DiagnosticSnapshot::Observed{owner:Observation::Failed(_),..}))
    }
    pub(crate) fn lines(&self, locale: Locale) -> Vec<String> {
        let tr = |en, es| match locale { Locale::En => en, Locale::Es => es };
        if self.directory.is_none() { return DiagnosticSnapshot::NotRequested.lines(locale); }
        if !self.supported() { return DiagnosticSnapshot::Unsupported.lines(locale); }
        if let Some(snapshot) = self.snapshot { return snapshot.lines(locale); }
        let status = match self.phase {
            Phase::Ready | Phase::Idle => tr("Ready. No request sent.", "Preparado. No se ha enviado ninguna consulta."),
            Phase::Working => tr("Reading local diagnostics…", "Consultando diagnóstico local…"),
            Phase::Cancelling => tr("Cancelling; waiting for the current I/O to finish.", "Cancelando; esperando a que termine la E/S actual."),
            Phase::Cancelled => tr("Cancelled. No observation retained.", "Cancelado. No se conserva ninguna observación."),
            Phase::WorkerFailed => tr("Worker unavailable. Retry explicitly.", "Worker no disponible. Reintenta explícitamente."),
            Phase::Observed => tr("No observation retained.", "No se conserva ninguna observación."),
        };
        vec![tr("Local diagnostics · manual observation", "Diagnóstico local · observación manual").into(), status.into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn queue() -> DiagnosticQueue {
        let mut q = DiagnosticQueue::default();
        q.configure(PathBuf::from("private-instance"));
        q
    }
    // Exercise the state machine without connecting to a socket. On builds
    // without the optional transport, the real public refresh remains blocked.
    fn stage(q: &mut DiagnosticQueue) {
        assert!(q.advance());
        q.phase = Phase::Working;
        q.pending = Some(DiagnosticRequest { revision: q.revision,
            directory: PathBuf::from("unused"), cancelled: Arc::new(AtomicBool::new(false)) });
    }
    #[test]
    fn default_never_queues_and_configuration_is_passive() {
        let q = DiagnosticQueue::default();
        assert!(q.controls().is_empty());
        assert!(!q.ready());
        let q = queue();
        assert!(!q.ready());
        assert_eq!(q.controls()[0].action.is_some(), cfg!(all(feature = "diagnostic-ipc", target_os = "linux")));
        assert!(q.controls()[1].action.is_none());
    }
    #[test]
    fn single_flight_and_wrong_completion_cannot_replace_current_state() {
        let mut q = queue();
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        assert!(q.take().is_none());
        assert!(q.refresh_action().is_none());
        assert!(!q.complete(DiagnosticCompletion { revision: req.revision()+1, result: Some(DiagnosticSnapshot::Unsupported) }));
        assert!(q.complete(DiagnosticCompletion { revision: req.revision(), result: Some(DiagnosticSnapshot::Unsupported) }));
        assert!(!q.complete(DiagnosticCompletion { revision: req.revision(), result: None }));
        assert_eq!(q.phase, Phase::Observed);
    }
    #[test]
    fn cancelled_inflight_result_is_discarded_and_cannot_overlap() {
        let mut q = queue();
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        let cancel = q.cancel_action();
        assert!(cancel.is_some_and(|action| q.apply(action)));
        assert!(req.cancelled.load(Ordering::Acquire));
        assert_eq!(q.phase, Phase::Cancelling);
        assert!(q.refresh_action().is_none());
        assert!(q.complete(DiagnosticCompletion { revision: req.revision(), result: Some(DiagnosticSnapshot::Unsupported) }));
        assert!(q.snapshot.is_none());
        assert_eq!(q.phase, Phase::Cancelled);
        assert!(cancel.is_some_and(|action| !q.apply(action)));
    }
    #[test]
    fn leave_cancels_pending_and_invalidates_previous_control() {
        let mut q = queue();
        stage(&mut q);
        let old = q.cancel_action();
        q.leave();
        assert!(!q.ready());
        assert!(q.take().is_none());
        assert_eq!(q.phase, Phase::Cancelled);
        assert!(old.is_some_and(|action| !q.apply(action)));
    }
    #[test]
    fn failure_releases_only_matching_worker_and_drop_signals_cancel() {
        let mut q = queue();
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        assert!(!q.start_failed(req.revision()+1));
        assert!(q.start_failed(req.revision()));
        assert_eq!(q.phase, Phase::WorkerFailed);
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        drop(q);
        assert!(req.cancelled.load(Ordering::Acquire));
        assert!(req.run().result.is_none());
    }
    #[cfg(all(feature = "diagnostic-ipc", target_os = "linux"))]
    #[test]
    fn real_refresh_action_is_one_use_and_clears_previous_snapshot() {
        let mut q = queue();
        q.snapshot = Some(DiagnosticSnapshot::Unsupported);
        let Some(action) = q.refresh_action() else { panic!("missing refresh"); };
        assert!(q.apply(action));
        assert!(q.snapshot.is_none());
        assert!(!q.apply(action));
        assert!(q.ready());
    }
}
