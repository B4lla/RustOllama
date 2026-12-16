//! Window-local single-flight diagnostic lifecycle. Only explicit controls issue work.
use crate::{Action, ControlSpec, Locale, Panel, Text};
use crate::diagnostic_view::{DiagnosticSnapshot, ReplayScope};
use crate::catalog_capture::{self, CatalogCapture, CatalogRequest, Snapshot as CatalogSnapshot, Failure as CatalogFailure};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase { Idle, Ready, Working, Cancelling, Cancelled, WorkerFailed, Observed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadKind { Ipc, Catalog, History, Preferences, Operations, Inventory }

pub struct DiagnosticRequest {
    revision: u64,
    directory: PathBuf,
    replay: Option<ReplayScope>,
    catalog: Option<CatalogRequest>,
    cancelled: Arc<AtomicBool>,
}
pub struct DiagnosticCompletion {
    revision: u64,
    result: Option<DiagnosticSnapshot>,
    catalog: Option<Result<CatalogSnapshot, CatalogFailure>>,
}
impl DiagnosticRequest {
    pub fn revision(&self) -> u64 { self.revision }
    pub fn run(self) -> DiagnosticCompletion {
        if let Some(request) = self.catalog {
            let catalog = request.run(&self.cancelled);
            return DiagnosticCompletion { revision: self.revision, result: None, catalog: Some(catalog) };
        }
        let result = match self.replay.as_ref() {
            Some(scope) => DiagnosticSnapshot::capture_scoped(&self.directory, &self.cancelled, Some(scope)),
            None => DiagnosticSnapshot::capture(&self.directory, &self.cancelled),
        };
        DiagnosticCompletion { revision: self.revision, result, catalog: None }
    }
}

pub(crate) struct DiagnosticQueue {
    directory: Option<PathBuf>,
    revision: u64,
    phase: Phase,
    pending: Option<DiagnosticRequest>,
    running: Option<(u64, Arc<AtomicBool>)>,
    snapshot: Option<DiagnosticSnapshot>,
    origin: Option<Panel>,
    kind: Option<ReadKind>,
    replay: Option<ReplayScope>,
    catalog: Option<CatalogCapture>,
    history: Option<crate::history_capture::HistoryCapture>,
    preferences: Option<crate::preferences_capture::Capture>,
    preferences_applied: bool,
    operations: Option<crate::operations_capture::Capture>,
    inventory: Option<crate::model_inventory::Request>,
    catalog_result: Option<Result<CatalogSnapshot, CatalogFailure>>,
    catalog_start: usize,
}
impl Default for DiagnosticQueue {
    fn default() -> Self {
        Self { directory: None, revision: 0, phase: Phase::Idle,
            pending: None, running: None, snapshot: None, origin: None, kind: None, replay: None, catalog: None, history: None, preferences: None, preferences_applied: false, operations: None, inventory: None, catalog_result: None, catalog_start: 0 }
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
    pub(crate) fn configure_replay(&mut self, scope: ReplayScope) {
        // Startup only; no request is queued and no grant is inferred.
        if self.directory.is_some() { self.replay = Some(scope); }
    }
    pub(crate) fn configure_catalog(&mut self, capture: CatalogCapture) {
        self.catalog = Some(capture);
        if self.phase == Phase::Idle { self.phase = Phase::Ready; }
    }
    pub(crate) fn configure_history(&mut self, capture: crate::history_capture::HistoryCapture) {
        self.history = Some(capture);
        if self.phase == Phase::Idle { self.phase = Phase::Ready; }
    }
    pub(crate) fn configure_preferences(&mut self, capture: crate::preferences_capture::Capture) {
        self.preferences = Some(capture);
        if self.phase == Phase::Idle { self.phase = Phase::Ready; }
    }
    pub(crate) fn configure_operations(&mut self, capture: crate::operations_capture::Capture) {
        self.operations = Some(capture);
        if self.phase == Phase::Idle { self.phase = Phase::Ready; }
    }
    pub(crate) fn configure_inventory(&mut self, request: crate::model_inventory::Request) {
        self.inventory = Some(request);
        if self.phase == Phase::Idle { self.phase = Phase::Ready; }
    }
    fn inventory_configured(&self, panel: Panel) -> bool { panel == Panel::Models && self.inventory.is_some() }
    fn operations_configured(&self, panel: Panel) -> bool { self.operations.is_some() && crate::operations_capture::supports(panel) }
    fn preferences_configured(&self, panel: Panel) -> bool { panel == Panel::Settings && self.preferences.is_some() }
    fn catalog_configured(&self, panel: Panel) -> bool { self.catalog.is_some() && catalog_capture::supports(panel) }
    fn history_configured(&self, panel: Panel) -> bool { panel == Panel::Chat && self.history.is_some() }
    fn catalog_panel(&self, panel: Panel) -> bool { self.catalog_configured(panel) || self.history_configured(panel) || self.preferences_configured(panel) || self.operations_configured(panel) || self.inventory_configured(panel) }
    pub(crate) fn visible(&self, panel: Panel) -> bool {
        self.catalog_panel(panel) || crate::diagnostic_view::supports_panel(panel)
    }
    fn available(&self, panel: Panel) -> bool {
        self.catalog_configured(panel) || (crate::diagnostic_view::supports_panel(panel) && self.supported())
    }
    fn clear_observation(&mut self) {
        self.clear_result();
        self.kind = None;
        self.origin = None;
    }
    fn clear_result(&mut self) {
        self.snapshot = None;
        self.catalog_result = None;
        self.catalog_start = 0;
        self.preferences_applied = false;
    }
    fn replay_for(&self, panel: Panel) -> Option<ReplayScope> {
        if panel == Panel::Audit { self.replay.clone() } else { None }
    }
    fn advance(&mut self) -> bool {
        let Some(next) = self.revision.checked_add(1) else { return false; };
        self.revision = next;
        true
    }
    fn supported(&self) -> bool {
        self.directory.is_some() && cfg!(all(feature = "diagnostic-ipc", target_os = "linux"))
    }
    fn refresh_action_for(&self, panel: Panel) -> Option<Action> {
        (self.available(panel) && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX)
            .then_some(Action::DiagnosticRefresh(self.revision))
    }
    fn history_action(&self, panel: Panel) -> Option<Action> {
        (self.history_configured(panel) && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX).then_some(Action::HistoryCaptureRead(self.revision))
    }
    fn inventory_action(&self, panel: Panel) -> Option<Action> {
        (self.inventory_configured(panel) && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX).then_some(Action::ModelInventoryRead(self.revision))
    }
    fn operations_action(&self, panel: Panel) -> Option<Action> {
        (self.operations_configured(panel) && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX).then_some(Action::OperationsRead { revision: self.revision, panel })
    }
    fn preferences_read_action(&self, panel: Panel) -> Option<Action> {
        (self.preferences_configured(panel) && self.pending.is_none() && self.running.is_none()
            && self.revision < u64::MAX).then_some(Action::PreferencesCaptureRead(self.revision))
    }
    fn preferences_apply_action(&self, panel: Panel) -> Option<Action> {
        if !self.preferences_configured(panel) || self.origin != Some(panel) || self.kind != Some(ReadKind::Preferences) ||
            self.preferences_applied || self.phase != Phase::Observed || self.revision == u64::MAX { return None; }
        self.catalog_result.as_ref()?.as_ref().ok()?.appearance()?;
        Some(Action::PreferencesCaptureApply(self.revision))
    }
    pub(crate) fn take_appearance(&mut self, panel: Panel, revision: u64) -> Option<(Option<crate::Theme>, Option<Locale>)> {
        if self.preferences_apply_action(panel) != Some(Action::PreferencesCaptureApply(revision)) { return None; }
        let appearance = self.catalog_result.as_ref()?.as_ref().ok()?.appearance()?;
        if !self.advance() { return None; }
        self.preferences_applied = true;
        Some(appearance)
    }
    pub(crate) fn invalidate_appearance_action(&mut self) {
        if self.kind == Some(ReadKind::Preferences) && !self.preferences_applied && self.phase == Phase::Observed {
            let _ = self.advance();
        }
    }
    fn cancel_action(&self) -> Option<Action> {
        (self.phase == Phase::Working && (self.pending.is_some() || self.running.is_some()))
            .then_some(Action::DiagnosticCancel(self.revision))
    }
    fn cancel_for(&self, panel: Panel) -> Option<Action> {
        // IPC has a deliberately shared diagnostic group; file/store reads do not.
        if self.origin == Some(panel) || (self.kind == Some(ReadKind::Ipc) && crate::diagnostic_view::supports_panel(panel)) {
            self.cancel_action()
        } else { None }
    }
    #[cfg(test)]
    fn refresh_action(&self) -> Option<Action> { self.refresh_action_for(Panel::Overview) }
    #[cfg(test)]
    fn controls(&self) -> Vec<ControlSpec> { self.controls_for(Panel::Overview) }
    pub(crate) fn controls_for(&self, panel: Panel) -> Vec<ControlSpec> {
        let capture = self.catalog_panel(panel);
        if !self.visible(panel) || (!capture && self.directory.is_none()) { return Vec::new(); }
        let mut controls = Vec::new();
        if !capture || self.catalog_configured(panel) || ((self.preferences_configured(panel) || self.operations_configured(panel)) && crate::diagnostic_view::supports_panel(panel) && self.directory.is_some()) {
            controls.push(ControlSpec { id: "diagnostic-refresh", label: if self.catalog_configured(panel) { Text::CatalogRead } else { Text::DiagnosticRefresh }, action: self.refresh_action_for(panel), selected: false });
        }
        if self.history_configured(panel) {
            controls.push(ControlSpec { id: "history-capture-read", label: Text::HistoryCaptureRead, action: self.history_action(panel), selected: false });
        }
        if self.preferences_configured(panel) {
            controls.push(ControlSpec { id: "preferences-capture-read", label: Text::PreferencesCaptureRead, action: self.preferences_read_action(panel), selected: false });
            controls.push(ControlSpec { id: "preferences-capture-apply", label: Text::PreferencesCaptureApply, action: self.preferences_apply_action(panel), selected: false });
        }
        if self.inventory_configured(panel) {
            controls.push(ControlSpec { id: "model-inventory-read", label: Text::ModelInventoryRead, action: self.inventory_action(panel), selected: false });
        }
        if self.operations_configured(panel) {
            controls.push(ControlSpec { id: "operations-read", label: if panel == Panel::Cluster { Text::ResourcesRead } else { Text::OperationsRead }, action: self.operations_action(panel), selected: false });
        }
        controls.push(ControlSpec { id: "diagnostic-cancel", label: if capture { Text::GitCaptureCancel } else { Text::DiagnosticCancel }, action: self.cancel_for(panel), selected: false });
        if self.catalog_configured(panel) || self.history_configured(panel) || self.inventory_configured(panel) || (self.operations_configured(panel) && matches!(panel, Panel::Models | Panel::Jobs)) {
            for (id, label, next) in [("catalog-previous", Text::Previous, false), ("catalog-next", Text::Next, true)] {
                controls.push(ControlSpec { id, label, action: self.catalog_page_action(panel, next), selected: false });
            }
        }
        controls
    }
    fn catalog_target(&self, panel: Panel, next: bool) -> Option<usize> {
        if !self.catalog_panel(panel) || self.origin != Some(panel) || self.phase != Phase::Observed { return None; }
        let snapshot = self.catalog_result.as_ref()?.as_ref().ok()?;
        if next { snapshot.next(self.catalog_start) } else { snapshot.previous(self.catalog_start) }
    }
    fn catalog_page_action(&self, panel: Panel, next: bool) -> Option<Action> {
        if self.revision == u64::MAX { return None; }
        self.catalog_target(panel, next).map(|_| Action::CatalogPage { revision: self.revision, next })
    }
    pub(crate) fn apply_on(&mut self, panel:Panel, action:Action) -> bool {
        if !self.visible(panel) { return false; }
        if let Action::CatalogPage { next, .. } = action {
            if self.catalog_page_action(panel, next) != Some(action) { return false; }
            let Some(target) = self.catalog_target(panel, next) else { return false; };
            if !self.advance() { return false; }
            self.catalog_start = target;
            return true;
        }
        let history = self.history_action(panel) == Some(action);
        let preferences = self.preferences_read_action(panel) == Some(action);
        let operations = self.operations_action(panel) == Some(action);
        let inventory = self.inventory_action(panel) == Some(action);
        if history || preferences || operations || inventory || self.refresh_action_for(panel) == Some(action) {
            let catalog = if inventory {
                self.inventory.clone().map(CatalogRequest::ModelInventory)
            } else if operations {
                self.operations.as_ref().and_then(|capture| capture.request(panel)).map(CatalogRequest::Operations)
            } else if preferences {
                self.preferences.clone().map(CatalogRequest::Preferences)
            } else if history {
                self.history.clone().map(CatalogRequest::History)
            } else { self.catalog.as_ref().and_then(|capture| capture.request(panel)) };
            let directory = if catalog.is_some() { PathBuf::new() }
                else { let Some(directory) = self.directory.clone() else { return false; }; directory };
            if !self.advance() { return false; }
            self.clear_observation(); // never display a previous result as fresh
            self.kind = Some(if inventory { ReadKind::Inventory } else if operations { ReadKind::Operations }
                else if preferences { ReadKind::Preferences } else if history { ReadKind::History }
                else if catalog.is_some() { ReadKind::Catalog } else { ReadKind::Ipc });
            self.origin = Some(panel);
            self.phase = Phase::Working;
            self.pending = Some(DiagnosticRequest { revision: self.revision, directory,
                replay: self.replay_for(panel), catalog, cancelled: Arc::new(AtomicBool::new(false)) });
            return true;
        }
        if self.cancel_for(panel) == Some(action) { self.cancel(); return true; }
        false
    }
    fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.phase = Phase::Cancelled;
        } else if let Some((_, flag)) = &self.running {
            flag.store(true, Ordering::Release);
            self.phase = Phase::Cancelling;
        } else { return; }
        self.clear_result();
        let _ = self.advance();
    }
    pub(crate) fn origin(&self)->Panel{self.origin.unwrap_or(Panel::Overview)}
    pub(crate) fn navigate(&mut self, from:Panel, to:Panel) {
        if from==to{return;}
        if self.catalog_panel(from) || self.catalog_panel(to) {
            // Different catalog sources and the IPC group are separate. Never
            // let a completion or its actions follow navigation to another panel.
            if self.phase == Phase::Working { self.cancel(); }
            else {
                self.clear_observation();
                if self.phase != Phase::Cancelling { self.phase = Phase::Ready; }
                let _ = self.advance();
            }
            return;
        }
        let from_supported=crate::diagnostic_view::supports_panel(from);
        let to_supported=crate::diagnostic_view::supports_panel(to);
        if from_supported&&!to_supported&&self.phase==Phase::Working{
            self.cancel();
        }else if from_supported||to_supported{
            // Invalidate controls on each transition; the already-started
            // request retains its own separately checked identity.
            let _=self.advance();
        }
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
        self.catalog_result = if cancelled { None } else { completion.catalog };
        self.catalog_start = 0;
        self.phase = if self.snapshot.is_some() || self.catalog_result.is_some() { Phase::Observed } else { Phase::Cancelled };
        let _ = self.advance();
        true
    }
    pub(crate) fn start_failed(&mut self, revision: u64) -> bool {
        let Some((running, flag)) = &self.running else { return false; };
        if *running != revision { return false; }
        let cancelled = flag.load(Ordering::Acquire);
        self.running = None;
        self.clear_result();
        self.phase = if cancelled { Phase::Cancelled } else { Phase::WorkerFailed };
        let _ = self.advance();
        true
    }
    pub(crate) fn failed(&self)->bool{
        self.phase==Phase::WorkerFailed||self.snapshot.is_some_and(DiagnosticSnapshot::failed)
            || self.catalog_result.as_ref().is_some_and(Result::is_err)
    }
    fn display_kind(&self, panel: Panel) -> Option<ReadKind> {
        if self.origin == Some(panel) {
            if let Some(kind) = self.kind { return Some(kind); }
        }
        // An explicitly configured IPC surface remains separate from an
        // offline source. In the absence of IPC, prefer direct inventory.
        if self.directory.is_some() && crate::diagnostic_view::supports_panel(panel) { return Some(ReadKind::Ipc); }
        if self.inventory_configured(panel) { return Some(ReadKind::Inventory); }
        if self.operations_configured(panel) { return Some(ReadKind::Operations); }
        if self.preferences_configured(panel) { return Some(ReadKind::Preferences); }
        if self.catalog_configured(panel) { return Some(ReadKind::Catalog); }
        if self.history_configured(panel) { return Some(ReadKind::History); }
        crate::diagnostic_view::supports_panel(panel).then_some(ReadKind::Ipc)
    }
    fn phase_for(&self, panel: Panel, kind: ReadKind) -> Phase {
        if self.kind == Some(kind) && (self.origin == Some(panel) ||
            (kind == ReadKind::Ipc && crate::diagnostic_view::supports_panel(panel))) {
            self.phase
        } else { Phase::Ready }
    }
    fn draining_other(&self, panel: Panel, kind: ReadKind) -> bool {
        self.running.is_some() && self.phase == Phase::Cancelling &&
            (self.origin != Some(panel) || self.kind != Some(kind))
    }
    pub(crate) fn lines(&self, panel:Panel, locale: Locale) -> Vec<String> {
        let Some(kind) = self.display_kind(panel) else { return Vec::new(); };
        if kind != ReadKind::Ipc { return self.catalog_lines(panel, locale, kind); }
        if !crate::diagnostic_view::supports_panel(panel){return Vec::new();}
        let tr = |en, es| match locale { Locale::En => en, Locale::Es => es };
        if self.directory.is_none() { return DiagnosticSnapshot::NotRequested.lines_for(panel,locale); }
        if !self.supported() { return DiagnosticSnapshot::Unsupported.lines_for(panel,locale); }
        if let Some(snapshot) = self.snapshot {
            let mut lines = snapshot.lines_for(panel,locale);
            self.append_replay_hint(panel, locale, &mut lines);
            return lines;
        }
        let status = match self.phase_for(panel, kind) {
            _ if self.draining_other(panel, kind) => tr("Another read is draining; no diagnostic request sent here.", "Otra lectura está finalizando; no se ha enviado diagnóstico aquí."),
            Phase::Ready | Phase::Idle => tr("Ready. No request sent.", "Preparado. No se ha enviado ninguna consulta."),
            Phase::Working => tr("Reading local diagnostics…", "Consultando diagnóstico local…"),
            Phase::Cancelling => tr("Cancelling; waiting for the current I/O to finish.", "Cancelando; esperando a que termine la E/S actual."),
            Phase::Cancelled => tr("Cancelled. No observation retained.", "Cancelado. No se conserva ninguna observación."),
            Phase::WorkerFailed => tr("Worker unavailable. Retry explicitly.", "Worker no disponible. Reintenta explícitamente."),
            Phase::Observed => tr("No observation retained.", "No se conserva ninguna observación."),
        };
        let mut lines = vec![tr("Local diagnostics · manual observation", "Diagnóstico local · observación manual").into(), status.into()];
        self.append_replay_hint(panel, locale, &mut lines);
        lines
    }
    fn catalog_lines(&self, panel: Panel, locale: Locale, kind: ReadKind) -> Vec<String> {
        let tr = |en, es| match locale { Locale::En => en, Locale::Es => es };
        let header = match kind {
            ReadKind::Inventory => crate::model_inventory::header(locale),
            ReadKind::Operations => crate::operations_capture::header(panel, locale),
            ReadKind::Preferences => crate::preferences_capture::header(locale),
            ReadKind::History => crate::history_capture::header(locale),
            ReadKind::Catalog | ReadKind::Ipc => catalog_capture::header(locale),
        };
        if self.origin == Some(panel) && self.kind == Some(kind) {
            if let Some(result) = &self.catalog_result {
                return match result {
                    Ok(snapshot) => {
                        let mut lines = snapshot.lines(locale, self.catalog_start);
                        if kind == ReadKind::Preferences && self.preferences_applied {
                            lines.push(tr("Apply action consumed; no database write. Read again for another review.",
                                "Acción de aplicar consumida; sin escritura en base de datos. Lee de nuevo para otra revisión.").into());
                        }
                        lines
                    }
                    Err(error) => vec![header.into(), catalog_capture::failure_text(locale, *error).into(),
                        tr("No records retained. Read explicitly again.", "Sin registros conservados. Repite la lectura explícitamente.").into()],
                };
            }
        }
        let status = match self.phase_for(panel, kind) {
            _ if self.draining_other(panel, kind) => tr("Another read is draining; no observation retained here.", "Otra lectura está finalizando; sin observación conservada aquí."),
            Phase::Working if kind == ReadKind::Inventory => tr("Reading local model store…", "Consultando almacén local de modelos…"),
            Phase::Working if panel == Panel::Cluster => tr("Reading local resource hint…", "Consultando estimación de recursos locales…"),
            Phase::Working => tr("Reading capture…", "Leyendo captura…"),
            Phase::Cancelling => tr("Cancelling previous read…", "Cancelando lectura anterior…"),
            Phase::Cancelled => tr("Cancelled. No capture retained.", "Cancelada. No se conserva la captura."),
            Phase::WorkerFailed => tr("Worker unavailable. Retry explicitly.", "Worker no disponible. Reintenta explícitamente."),
            _ if kind == ReadKind::Inventory => tr("Ready for explicit local store read; no model activation.", "Preparado para lectura explícita del almacén; sin activar modelos."),
            _ if panel == Panel::Cluster => tr("Ready for explicit local observation; no remote connection.", "Preparado para observación local explícita; sin conexión remota."),
            _ => tr("Ready for explicit capture read; no database connection.", "Preparado para leer captura explícita; sin conexión a la base de datos."),
        };
        vec![header.into(), status.into()]
    }
    fn append_replay_hint(&self, panel: Panel, locale: Locale, lines: &mut Vec<String>) {
        if panel != Panel::Audit { return; }
        let hint = match (self.replay.is_some(), locale) {
            (true, Locale::En) => "Replay scope configured for explicit Audit refresh only; daemon grant still required.",
            (true, Locale::Es) => "Ámbito de replay configurado solo para actualizar Auditoría; requiere concesión del daemon.",
            (false, Locale::En) => "Replay not configured; no replay request will be sent.",
            (false, Locale::Es) => "Replay no configurado; no se enviará una consulta de replay.",
        };
        lines.push(hint.into());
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
        q.kind = Some(ReadKind::Ipc);
        q.pending = Some(DiagnosticRequest { revision: q.revision,
            directory: PathBuf::from("unused"), replay: None, catalog: None, cancelled: Arc::new(AtomicBool::new(false)) });
    }
    #[test]
    fn mixed_inventory_and_capture_keep_exact_source_on_failure() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let args = ["fixtures","--operations-capture","unused-m","unused-u","unused-p","unused-s","unused-j"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(capture)) = crate::operations_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let args = vec!["fixtures".into(),"--model-store-view".into(),dir.path().as_os_str().to_owned()];
        let (_,Some(inventory)) = crate::model_inventory::split_startup_args(args)? else {panic!("missing store");};
        let mut q = DiagnosticQueue::default();q.configure_operations(capture);q.configure_inventory(inventory);
        assert_eq!(q.display_kind(Panel::Models),Some(ReadKind::Inventory));
        let Some(action)=q.operations_action(Panel::Models) else{panic!("missing operation");};
        assert!(q.apply_on(Panel::Models,action));
        let Some(req)=q.take() else{panic!("missing work");};
        assert!(q.start_failed(req.revision()));
        assert_eq!(q.display_kind(Panel::Models),Some(ReadKind::Operations));
        assert_eq!(q.lines(Panel::Models,Locale::En).first().map(String::as_str),Some(crate::operations_capture::header(Panel::Models,Locale::En)));
        let Some(action)=q.inventory_action(Panel::Models) else{panic!("missing store action");};
        assert!(q.apply_on(Panel::Models,action));
        let Some(req)=q.take() else{panic!("missing work");};
        assert!(q.complete(req.run()));
        assert!(q.failed());
        assert_eq!(q.lines(Panel::Models,Locale::En).first().map(String::as_str),Some(crate::model_inventory::header(Locale::En)));
        assert!(!q.lines(Panel::Providers,Locale::En).join(" ").contains("failed"));
        Ok(())
    }
    #[test]
    fn cancelled_source_drains_without_leaking_into_destination() -> std::io::Result<()> {
        let args = ["fixtures","--operations-capture","unused-m","unused-u","unused-p","unused-s","unused-j"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_,Some(capture))=crate::operations_capture::split_startup_args(args)? else{panic!("missing capture");};
        let mut q=DiagnosticQueue::default();q.configure_operations(capture);
        let Some(read)=q.operations_action(Panel::Cluster) else{panic!("missing read");};
        assert!(q.apply_on(Panel::Cluster,read));
        let Some(req)=q.take() else{panic!("missing work");};
        assert!(q.cancel_for(Panel::Models).is_none());
        q.navigate(Panel::Cluster,Panel::Models);
        assert!(q.lines(Panel::Models,Locale::En).join(" ").contains("Another read is draining"));
        assert!(q.operations_action(Panel::Models).is_none());
        assert!(q.complete(req.run()));
        assert!(!q.lines(Panel::Models,Locale::En).join(" ").contains("Cancelled"));
        assert!(q.operations_action(Panel::Models).is_some());
        Ok(())
    }
    #[test]
    fn inventory_cancel_drops_late_result() -> std::io::Result<()> {
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--model-store-view".into(),dir.path().as_os_str().to_owned()];
        let (_,Some(request))=crate::model_inventory::split_startup_args(args)? else{panic!("missing request");};
        let mut q=DiagnosticQueue::default();q.configure_inventory(request);
        assert!(!q.ready());
        assert!(q.inventory_action(Panel::Providers).is_none());
        let Some(read)=q.inventory_action(Panel::Models) else{panic!("missing read");};
        assert!(q.apply_on(Panel::Models,read));
        let Some(work)=q.take() else{panic!("missing request");};
        q.navigate(Panel::Models,Panel::Chat);
        assert!(q.complete(work.run()));
        assert!(q.catalog_result.is_none());assert!(!q.failed());
        assert!(!q.apply_on(Panel::Models,read));
        Ok(())
    }
    #[test]
    fn operations_controls_are_panel_bound_and_cancel_late_results() -> std::io::Result<()> {
        let args = ["fixtures","--operations-capture","unused-m","unused-u","unused-p","unused-s","unused-j"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(capture)) = crate::operations_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default(); q.configure_operations(capture);
        assert!(!q.ready());
        assert!(q.operations_action(Panel::Chat).is_none());
        let Some(resources) = q.operations_action(Panel::Cluster) else { panic!("missing action"); };
        assert!(!q.apply_on(Panel::Providers, resources));
        assert!(q.apply_on(Panel::Cluster, resources));
        let Some(work) = q.take() else { panic!("missing request"); };
        assert!(q.take().is_none());
        q.navigate(Panel::Cluster, Panel::Models);
        assert!(work.cancelled.load(Ordering::Acquire));
        assert!(q.complete(work.run()));
        assert!(q.catalog_result.is_none());
        assert!(!q.failed());
        assert!(!q.apply_on(Panel::Cluster, resources));
        Ok(())
    }
    #[test]
    fn operations_local_observation_never_reaches_other_panels() -> std::io::Result<()> {
        let args = ["fixtures","--operations-capture","unused-m","unused-u","unused-p","unused-s","unused-j"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(capture)) = crate::operations_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default(); q.configure_operations(capture);
        let Some(read) = q.operations_action(Panel::Cluster) else { panic!("missing action"); };
        assert!(q.apply_on(Panel::Cluster, read));
        let Some(work) = q.take() else { panic!("missing work"); };
        assert!(q.complete(work.run()));
        assert!(q.lines(Panel::Cluster, Locale::En).join(" ").contains("Available thread parallelism hint"));
        q.navigate(Panel::Cluster, Panel::Jobs);
        assert!(!q.lines(Panel::Jobs, Locale::En).join(" ").contains("Available thread parallelism hint"));
        Ok(())
    }
    #[test]
    fn preference_capture_coexists_with_diagnostics_and_requires_one_use_apply() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let t = dir.path().join("theme"); let l = dir.path().join("language");
        std::fs::write(&t, "value=dark source_kind=global source_id=global\n")?;
        std::fs::write(&l, "value=es source_kind=global source_id=global\n")?;
        let args = vec!["fixtures".into(), "--preferences-capture".into(), t.into_os_string(), l.into_os_string(),
            "global".into(), "global".into()];
        let (_, Some(capture)) = crate::preferences_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default();
        q.configure(dir.path().join("unused-diagnostic")); q.configure_preferences(capture);
        assert!(!q.ready());
        assert_eq!(q.controls_for(Panel::Settings).len(), 4);
        assert!(q.preferences_read_action(Panel::Overview).is_none());
        assert!(q.preferences_apply_action(Panel::Settings).is_none());
        let Some(read) = q.preferences_read_action(Panel::Settings) else { panic!("missing read"); };
        assert!(q.apply_on(Panel::Settings, read));
        assert!(!q.apply_on(Panel::Settings, read));
        let Some(request) = q.take() else { panic!("missing request"); };
        assert!(q.complete(request.run()));
        let Some(Action::PreferencesCaptureApply(rev)) = q.preferences_apply_action(Panel::Settings) else { panic!("missing apply"); };
        q.invalidate_appearance_action();
        assert!(q.take_appearance(Panel::Settings, rev).is_none());
        let Some(Action::PreferencesCaptureApply(rev)) = q.preferences_apply_action(Panel::Settings) else { panic!("missing apply"); };
        assert!(q.take_appearance(Panel::Overview, rev).is_none());
        assert_eq!(q.take_appearance(Panel::Settings, rev), Some((Some(crate::Theme::Dark), Some(Locale::Es))));
        assert!(q.take_appearance(Panel::Settings, rev).is_none());
        q.navigate(Panel::Settings, Panel::Overview);
        assert!(q.catalog_result.is_none());
        Ok(())
    }
    #[test]
    fn model_explicit_apply_updates_window_only_and_does_not_touch_files() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let t = dir.path().join("theme"); let l = dir.path().join("language");
        let theme = "value=dark source_kind=global source_id=global\n";
        let language = "value=es source_kind=global source_id=global\n";
        std::fs::write(&t, theme)?; std::fs::write(&l, language)?;
        let args = vec!["fixtures".into(), "--preferences-capture".into(), t.clone().into_os_string(), l.clone().into_os_string(),
            "global".into(), "global".into()];
        let (_, Some(capture)) = crate::preferences_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut model = crate::Model::new(dir.path().to_path_buf())?;
        model.diagnostic.configure_preferences(capture);
        assert!(model.dispatch(Action::Select(Panel::Settings)));
        let Some(read) = model.diagnostic.preferences_read_action(Panel::Settings) else { panic!("missing read"); };
        assert!(model.dispatch(read));
        let Some(work) = model.take_diagnostic() else { panic!("missing request"); };
        assert!(model.complete_diagnostic(work.run()));
        assert_eq!(model.preferences(), crate::Preferences::default());
        let Some(apply) = model.diagnostic.preferences_apply_action(Panel::Settings) else { panic!("missing apply"); };
        assert!(model.dispatch(apply)); assert!(!model.dispatch(apply));
        assert_eq!(model.preferences().theme, crate::Theme::Dark);
        assert_eq!(model.locale(), Locale::Es);
        assert_eq!(std::fs::read_to_string(t)?, theme);
        assert_eq!(std::fs::read_to_string(l)?, language);
        Ok(())
    }
    #[test]
    fn history_capture_is_explicit_inert_and_cleared_on_navigation() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("history");
        std::fs::write(&file, "sequence=1 message=m role=user created_ms=0 body=local-review-only\n")?;
        let args = vec!["fixtures".into(), "--history-capture".into(), file.into_os_string(), "chat".into(), "0".into()];
        let (_, Some(capture)) = crate::history_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default();
        q.configure_history(capture);
        assert!(!q.ready());
        assert!(q.history_action(Panel::Library).is_none());
        assert!(q.refresh_action_for(Panel::Chat).is_none());
        let Some(read) = q.history_action(Panel::Chat) else { panic!("missing read"); };
        assert!(q.apply_on(Panel::Chat, read));
        assert!(!q.apply_on(Panel::Chat, read));
        let Some(request) = q.take() else { panic!("missing work"); };
        assert!(q.complete(request.run()));
        assert!(q.lines(Panel::Chat, Locale::En).join(" ").contains("local-review-only"));
        q.navigate(Panel::Chat, Panel::Overview);
        assert!(q.catalog_result.is_none());
        assert!(!q.lines(Panel::Overview, Locale::En).join(" ").contains("local-review-only"));
        assert!(!q.apply_on(Panel::Chat, read));
        Ok(())
    }
    #[test]
    fn history_and_catalog_actions_do_not_alias_or_share_results() -> std::io::Result<()> {
        let args = ["fixtures", "--history-capture", "unused-h", "chat", "0"].into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(history)) = crate::history_capture::split_startup_args(args)? else { panic!("missing history"); };
        let args = ["fixtures", "--catalog-capture", "unused-c", "unused-w", "unused-p", "w"].into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(catalog)) = catalog_capture::split_startup_args(args)? else { panic!("missing catalog"); };
        let mut q = DiagnosticQueue::default();
        q.configure_history(history); q.configure_catalog(catalog);
        let Some(read) = q.history_action(Panel::Chat) else { panic!("missing history action"); };
        let Some(list) = q.refresh_action_for(Panel::Chat) else { panic!("missing catalog action"); };
        assert_ne!(read, list);
        assert!(q.apply_on(Panel::Chat, read));
        assert!(!q.apply_on(Panel::Chat, list));
        let Some(request) = q.take() else { panic!("missing request"); };
        q.navigate(Panel::Chat, Panel::Library);
        assert!(request.cancelled.load(Ordering::Acquire));
        assert!(q.complete(request.run()));
        assert!(q.catalog_result.is_none()); assert!(!q.failed());
        Ok(())
    }
    #[test]
    fn catalog_uses_same_worker_without_ipc_and_rejects_stale_pages() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chats");
        std::fs::write(&path, (0..6).map(|n| format!("chat=c{n} created_ms=0\n")).collect::<String>())?;
        let args = vec![std::ffi::OsString::from("fixtures"), "--catalog-capture".into(), path.into_os_string(),
            "unused-w".into(), "unused-p".into(), "w".into()];
        let (_, Some(capture)) = catalog_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default();
        q.configure_catalog(capture);
        assert!(!q.ready());
        assert!(q.refresh_action_for(Panel::Overview).is_none());
        let Some(refresh) = q.refresh_action_for(Panel::Chat) else { panic!("missing capture action"); };
        assert!(q.apply_on(Panel::Chat, refresh));
        assert!(!q.apply_on(Panel::Chat, refresh));
        let Some(request) = q.take() else { panic!("missing request"); };
        assert!(q.take().is_none());
        assert!(q.complete(request.run()));
        let Some(next) = q.catalog_page_action(Panel::Chat, true) else { panic!("missing next page"); };
        assert!(q.apply_on(Panel::Chat, next));
        assert!(!q.apply_on(Panel::Chat, next));
        assert!(q.lines(Panel::Chat, Locale::En).join(" ").contains("c5"));
        q.navigate(Panel::Chat, Panel::Library);
        assert!(!q.lines(Panel::Library, Locale::En).join(" ").contains("c5"));
        assert!(!q.apply_on(Panel::Library, next));
        Ok(())
    }
    #[test]
    fn catalog_cancel_on_navigation_drops_late_completion() -> std::io::Result<()> {
        let args = ["fixtures", "--catalog-capture", "unused-c", "unused-w", "unused-p", "w"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(capture)) = catalog_capture::split_startup_args(args)? else { panic!("missing capture"); };
        let mut q = DiagnosticQueue::default();
        q.configure_catalog(capture);
        let Some(refresh) = q.refresh_action_for(Panel::Chat) else { panic!("missing refresh"); };
        assert!(q.apply_on(Panel::Chat, refresh));
        let Some(request) = q.take() else { panic!("missing request"); };
        q.navigate(Panel::Chat, Panel::Library);
        assert!(request.cancelled.load(Ordering::Acquire));
        assert!(q.refresh_action_for(Panel::Library).is_none());
        assert!(q.complete(request.run()));
        assert!(q.catalog_result.is_none());
        assert!(!q.failed());
        assert!(q.refresh_action_for(Panel::Library).is_some());
        Ok(())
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
    fn replay_scope_is_passive_and_only_selected_for_audit() -> std::io::Result<()> {
        let args = ["fixtures", "--diagnostic-dir", "private", "--diagnostic-replay", "run", "ui"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(scope)) = crate::diagnostic_view::split_replay_args(args)? else { panic!("missing scope"); };
        let mut q = queue();
        q.configure_replay(scope);
        assert!(!q.ready());
        assert!(q.replay_for(Panel::Audit).is_some());
        for panel in [Panel::Overview, Panel::Security, Panel::Jobs, Panel::Settings, Panel::Agents, Panel::Performance] {
            assert!(q.replay_for(panel).is_none());
        }
        Ok(())
    }
    #[cfg(all(feature = "diagnostic-ipc", target_os = "linux"))]
    #[test]
    fn only_audit_refresh_stages_replay_and_cancel_drops_it() -> std::io::Result<()> {
        let args = ["fixtures", "--diagnostic-dir", "private", "--diagnostic-replay", "run", "ui"]
            .into_iter().map(std::ffi::OsString::from).collect();
        let (_, Some(scope)) = crate::diagnostic_view::split_replay_args(args)? else { panic!("missing scope"); };
        let mut q = queue();
        q.configure_replay(scope);
        let Some(refresh) = q.refresh_action() else { panic!("missing refresh"); };
        assert!(q.apply_on(Panel::Overview, refresh));
        assert!(q.pending.as_ref().is_some_and(|r| r.replay.is_none()));
        q.navigate(Panel::Overview, Panel::Audit);
        assert!(q.pending.as_ref().is_some_and(|r| r.replay.is_none()));
        q.cancel();
        let Some(refresh) = q.refresh_action() else { panic!("missing refresh"); };
        assert!(q.apply_on(Panel::Audit, refresh));
        assert!(q.pending.as_ref().is_some_and(|r| r.replay.is_some()));
        q.navigate(Panel::Audit, Panel::Chat);
        assert!(!q.ready());
        Ok(())
    }
    #[test]
    fn single_flight_and_wrong_completion_cannot_replace_current_state() {
        let mut q = queue();
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        assert!(q.take().is_none());
        assert!(q.refresh_action().is_none());
        assert!(!q.complete(DiagnosticCompletion { revision: req.revision()+1, result: Some(DiagnosticSnapshot::Unsupported), catalog: None }));
        assert!(q.complete(DiagnosticCompletion { revision: req.revision(), result: Some(DiagnosticSnapshot::Unsupported), catalog: None }));
        assert!(!q.complete(DiagnosticCompletion { revision: req.revision(), result: None, catalog: None }));
        assert_eq!(q.phase, Phase::Observed);
    }
    #[test]
    fn cancelled_inflight_result_is_discarded_and_cannot_overlap() {
        let mut q = queue();
        stage(&mut q);
        let Some(req) = q.take() else { panic!("missing staged work"); };
        let cancel = q.cancel_action();
        assert!(cancel.is_some_and(|action| q.apply_on(Panel::Overview,action)));
        assert!(req.cancelled.load(Ordering::Acquire));
        assert_eq!(q.phase, Phase::Cancelling);
        assert!(q.refresh_action().is_none());
        assert!(q.complete(DiagnosticCompletion { revision: req.revision(), result: Some(DiagnosticSnapshot::Unsupported), catalog: None }));
        assert!(q.snapshot.is_none());
        assert_eq!(q.phase, Phase::Cancelled);
        assert!(cancel.is_some_and(|action| !q.apply_on(Panel::Overview,action)));
    }
    #[test]
    fn leave_cancels_pending_and_invalidates_previous_control() {
        let mut q = queue();
        stage(&mut q);
        let old = q.cancel_action();
        q.navigate(Panel::Overview,Panel::Chat);
        assert!(!q.ready());
        assert!(q.take().is_none());
        assert_eq!(q.phase, Phase::Cancelled);
        assert!(old.is_some_and(|action| !q.apply_on(Panel::Overview,action)));
    }
    #[test]
    fn switching_between_diagnostic_panels_preserves_worker_and_rejects_old_controls() {
        let mut q=queue();stage(&mut q);q.origin=Some(Panel::Settings);
        let old=q.cancel_action();
        let Some(req)=q.take()else{panic!("missing work");};
        q.navigate(Panel::Settings,Panel::Jobs);
        assert!(old.is_some_and(|a|!q.apply_on(Panel::Jobs,a)));
        assert!(!req.cancelled.load(Ordering::Acquire));
        assert!(q.cancel_action().is_some());assert_eq!(q.origin(),Panel::Settings);
        assert!(q.complete(DiagnosticCompletion{revision:req.revision(),result: Some(DiagnosticSnapshot::Unsupported), catalog: None}));
        assert!(q.snapshot.is_some());
        q.navigate(Panel::Jobs,Panel::Chat);
        assert!(q.snapshot.is_some());assert!(!q.ready());
    }
    #[test]
    fn navigation_out_of_group_cancels_and_cannot_replay_old_completion() {
        let mut q=queue();stage(&mut q);
        let Some(req)=q.take()else{panic!("missing work");};
        q.navigate(Panel::Audit,Panel::Source);
        assert!(req.cancelled.load(Ordering::Acquire));assert!(q.cancel_action().is_none());
        q.navigate(Panel::Source,Panel::Security);
        assert!(!q.ready());
        assert!(q.complete(DiagnosticCompletion{revision:req.revision(),result: Some(DiagnosticSnapshot::Unsupported), catalog: None}));
        assert!(q.snapshot.is_none());assert!(!q.failed());
        assert!(!q.complete(DiagnosticCompletion{revision:req.revision(),result: Some(DiagnosticSnapshot::Unsupported), catalog: None}));
    }
    #[test]
    fn unsupported_panels_cannot_use_controls_and_unconfigured_is_passive() {
        let mut q=queue();stage(&mut q);
        let cancel=q.cancel_action();
        assert!(cancel.is_some_and(|a|!q.apply_on(Panel::Chat,a)));
        assert!(q.ready());
        let q=DiagnosticQueue::default();
        assert!(q.lines(Panel::Chat,Locale::En).is_empty());
        assert!(q.lines(Panel::Settings,Locale::Es).join(" ").contains("No solicitado"));
        assert!(q.controls().is_empty());assert!(!q.ready());
    }
    #[test]
    fn model_projects_shared_diagnostics_without_implicit_io()->std::io::Result<()>{
        let dir=tempfile::tempdir()?;
        std::fs::write(dir.path().join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=crate::Model::new(dir.path().to_path_buf())?;
        m.diagnostic.configure(dir.path().join("unused-endpoint"));
        for panel in [Panel::Settings,Panel::Security,Panel::Audit,Panel::Agents,Panel::Jobs,Panel::Performance]{
            assert!(m.dispatch(Action::Select(panel)));
            assert!(m.diagnostic_visible());
            assert!(!m.diagnostic_lines().is_empty());
            assert_eq!(m.diagnostic_controls().len(),2);
            assert!(!m.diagnostic_ready());
        }
        assert!(m.dispatch(Action::Select(Panel::Providers)));
        assert!(!m.diagnostic_visible());assert!(m.diagnostic_controls().is_empty());
        assert!(m.diagnostic_lines().is_empty());assert!(!m.diagnostic_ready());Ok(())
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
        assert!(q.apply_on(Panel::Overview,action));
        assert!(q.snapshot.is_none());
        assert!(!q.apply_on(Panel::Overview,action));
        assert!(q.ready());
    }
}
