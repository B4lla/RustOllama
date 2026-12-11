//! Optional F00a diagnostic bridge. Never a source of authority or a live product session.
//! The explicit startup argument enables a window-local, user-triggered read-only probe.
//! No socket is opened on startup; cancellation is cooperative between operations.
use crate::{Locale, Panel};
use std::{ffi::OsString, io, path::{Path, PathBuf}};

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<PathBuf>)> {
    let occurrences = args.iter().enumerate()
        .filter_map(|(i, arg)| (arg == "--diagnostic-dir").then_some(i))
        .collect::<Vec<_>>();
    if occurrences.is_empty() { return Ok((args, None)); }
    if occurrences.len() != 1 || occurrences[0] == 0 || occurrences[0].checked_add(2) != Some(args.len()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "--diagnostic-dir must follow the fixture/session arguments and have one directory"));
    }
    let mut tail = args.split_off(occurrences[0]);
    let dir = tail.pop().filter(|v| !v.is_empty() && v != "--session-dir" && v != "--session-slot")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing diagnostic directory"))?;
    Ok((args, Some(PathBuf::from(dir))))
}

/// Explicit, window-local selectors. They are not credentials or grants.
#[derive(Clone)]
pub(crate) struct ReplayScope { run: String, client: String }

pub(crate) fn split_replay_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<ReplayScope>)> {
    let occurrences: Vec<_> = args.iter().enumerate()
        .filter_map(|(i, arg)| (arg == "--diagnostic-replay").then_some(i)).collect();
    if occurrences.is_empty() { return Ok((args, None)); }
    let i = occurrences[0];
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--diagnostic-replay requires final run/client IDs after --diagnostic-dir");
    if occurrences.len() != 1 || i < 3 || i.checked_add(3) != Some(args.len())
        || args[i-2] != "--diagnostic-dir" { return Err(invalid()); }
    let mut suffix = args.split_off(i).into_iter().skip(1);
    // Same bounded ASCII grammar as domain::Id; the transport validates again.
    let id = |arg: Option<OsString>| -> io::Result<String> {
        arg.and_then(|s| s.into_string().ok())
            .filter(|s| !s.is_empty() && s.len() <= 128 &&
                s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
            .ok_or_else(invalid)
    };
    Ok((args, Some(ReplayScope { run: id(suffix.next())?, client: id(suffix.next())? })))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // variants are used by the optional Linux transport
pub(crate) enum Failure { Io, Invalid, Incompatible, Unsupported, Timeout, Identity, Path, Runtime }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Observation<T> { Unavailable, Failed(Failure), Value(T) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Storage { schema: u32, wal: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owner { runs: u64, interrupted: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReplayEvent { sequence: u64, timestamp_ms: u64, state: &'static str }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Replay { acknowledged: u64, next: Option<ReplayEvent> }

fn replay_lines(locale: Locale, observation: Observation<Replay>) -> Vec<String> {
    let mut lines = vec![phrase(locale, "Explicit replay scope · read-only metadata",
        "Ámbito de replay explícito · metadatos de solo lectura").into()];
    match observation {
        Observation::Value(value) => {
            lines.push(format!("{}: {}", phrase(locale, "Acknowledged cursor", "Cursor confirmado"), value.acknowledged));
            match value.next {
                Some(event) => lines.push(format!("{}: {}; {}: {}; {}: {}",
                    phrase(locale, "Next sequence", "Siguiente secuencia"), event.sequence,
                    phrase(locale, "Timestamp (Unix ms)", "Marca temporal (Unix ms)"), event.timestamp_ms,
                    phrase(locale, "Protocol state", "Estado del protocolo"), event.state)),
                None => lines.push(phrase(locale, "No pending event for this scope at observation time.",
                    "No hay evento pendiente para este ámbito en el momento de la consulta.").into()),
            }
        }
        Observation::Unavailable => lines.push(phrase(locale,
            "Unavailable (no authorized metadata returned); not an empty timeline.",
            "No disponible (sin metadatos autorizados devueltos); no equivale a una cronología vacía.").into()),
        Observation::Failed(error) => lines.push(format!("{}: {}", phrase(locale, "Unknown", "Desconocido"), failure_text(locale, error))),
    }
    lines.push(phrase(locale, "No event payload, acknowledgement, grant or replay execution. Refresh explicitly.",
        "Sin contenido de evento, ACK, concesión ni ejecución de replay. Actualiza explícitamente.").into());
    lines
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DiagnosticSnapshot {
    #[default]
    NotRequested,
    #[allow(dead_code)]
    Unsupported,
    #[allow(dead_code)]
    Observed { ping: Observation<()>, storage: Observation<Storage>, owner: Observation<Owner>, replay: Option<Observation<Replay>> },
}

fn phrase(locale: Locale, en: &'static str, es: &'static str) -> &'static str {
    match locale { Locale::En => en, Locale::Es => es }
}
fn failure_text(locale: Locale, failure: Failure) -> &'static str {
    match failure {
        Failure::Io => phrase(locale, "I/O failed", "fallo de E/S"),
        Failure::Invalid => phrase(locale, "invalid response", "respuesta inválida"),
        Failure::Incompatible => phrase(locale, "incompatible protocol", "protocolo incompatible"),
        Failure::Unsupported => phrase(locale, "operation unsupported", "operación no soportada"),
        Failure::Timeout => phrase(locale, "deadline exceeded", "plazo agotado"),
        Failure::Identity => phrase(locale, "peer identity rejected", "identidad del par rechazada"),
        Failure::Path => phrase(locale, "unsafe endpoint path", "ruta de endpoint insegura"),
        Failure::Runtime => phrase(locale, "diagnostic runtime unavailable", "runtime de diagnóstico no disponible"),
    }
}
fn describe<T>(locale: Locale, observation: Observation<T>, value: impl FnOnce(T) -> String) -> String {
    match observation {
        Observation::Unavailable => phrase(locale, "unavailable (not zero)", "no disponible (no equivale a cero)").into(),
        Observation::Failed(failure) => format!("{}: {}", phrase(locale, "unknown", "desconocido"), failure_text(locale, failure)),
        Observation::Value(v) => value(v),
    }
}
/// Only these panels have a meaningful projection of this diagnostic contract.
pub(crate) fn supports_panel(panel: Panel) -> bool {
    matches!(panel, Panel::Overview | Panel::Settings | Panel::Security |
        Panel::Agents | Panel::Jobs | Panel::Audit | Panel::Performance)
}

impl DiagnosticSnapshot {
    pub(crate) fn failed(self) -> bool {
        matches!(self, Self::Observed { ping: Observation::Failed(_), .. } |
            Self::Observed { storage: Observation::Failed(_), .. } |
            Self::Observed { owner: Observation::Failed(_), .. } |
            Self::Observed { replay: Some(Observation::Failed(_)), .. })
    }
    pub(crate) fn capture(dir: &Path, cancelled: &std::sync::atomic::AtomicBool) -> Option<Self> {
        Self::capture_scoped(dir, cancelled, None)
    }
    pub(crate) fn capture_scoped(dir: &Path, cancelled: &std::sync::atomic::AtomicBool,
        replay: Option<&ReplayScope>) -> Option<Self> {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) { return None; }
        #[cfg(all(feature = "diagnostic-ipc", target_os = "linux"))]
        { linux::capture(dir, cancelled, replay) }
        #[cfg(not(all(feature = "diagnostic-ipc", target_os = "linux")))]
        { let _ = (dir, replay); Some(Self::Unsupported) }
    }

    #[cfg(test)]
    pub(crate) fn lines(self, locale: Locale) -> Vec<String> {
        self.lines_for(Panel::Overview, locale)
    }
    pub(crate) fn lines_for(self, panel: Panel, locale: Locale) -> Vec<String> {
        if !supports_panel(panel) { return Vec::new(); }
        let header = phrase(locale, "Local diagnostics · manual observation", "Diagnóstico local · observación manual");
        match self {
            Self::NotRequested => vec![header.into(), phrase(locale,
                "Not requested. No diagnostic connection opened.",
                "No solicitado. No se abrió una conexión de diagnóstico.").into()],
            Self::Unsupported => vec![header.into(), phrase(locale,
                "Unavailable: requires Linux and the diagnostic-ipc feature.",
                "No disponible: requiere Linux y la feature diagnostic-ipc.").into()],
            Self::Observed { ping, storage, owner, replay } => {
                let ping = describe(locale, ping, |_| phrase(locale,
                    "validated reply (not a health or latency measurement)",
                    "respuesta validada (no mide salud ni latencia)").into());
                let storage = describe(locale, storage, |s| format!("{} {}; WAL: {}",
                    phrase(locale, "schema", "esquema"), s.schema,
                    if s.wal { phrase(locale, "enabled", "activo") } else { phrase(locale, "disabled", "inactivo") }));
                let owner = describe(locale, owner, |o| format!("{} {}; {} {}",
                    phrase(locale, "runs:", "ejecuciones:"), o.runs,
                    phrase(locale, "interrupted:", "interrumpidas:"), o.interrupted));
                let mut lines = vec![header.into(),
                    format!("{}: {ping}", phrase(locale, "Daemon response", "Respuesta del daemon"))];
                if matches!(panel,Panel::Overview|Panel::Settings|Panel::Security|Panel::Audit) {
                    lines.push(format!("{}: {storage}", phrase(locale, "Storage", "Almacenamiento")));
                }
                if matches!(panel,Panel::Overview|Panel::Agents|Panel::Jobs|Panel::Audit) {
                    lines.push(format!("{}: {owner}", phrase(locale, "Local owner", "Propietario local")));
                }
                let boundary = match panel {
                    Panel::Settings | Panel::Security => phrase(locale,
                        "Schema/WAL observation only; no permission, backup or policy verification.",
                        "Solo observación de esquema/WAL; no verifica permisos, copias ni políticas."),
                    Panel::Agents | Panel::Jobs => phrase(locale,
                        "Aggregate run counts only; not task, agent or schedule status.",
                        "Solo recuentos agregados de ejecuciones; no son estados de tareas, agentes ni horarios."),
                    Panel::Audit => phrase(locale,
                        "Aggregate diagnostic counts; not an audit journal or event replay.",
                        "Recuentos diagnósticos agregados; no son diario de auditoría ni replay de eventos."),
                    Panel::Performance => phrase(locale,
                        "Response observed only; no latency, resource, GPU or throughput telemetry.",
                        "Solo respuesta observada; sin telemetría de latencia, recursos, GPU ni rendimiento."),
                    _ => phrase(locale,
                        "Independent read-only observations; not atomic or live. Refresh explicitly.",
                        "Observaciones independientes y de solo lectura; no son atómicas ni en vivo. Actualiza explícitamente."),
                };
                lines.push(boundary.into());
                if panel == Panel::Audit {
                    if let Some(replay) = replay { lines.extend(replay_lines(locale, replay)); }
                }
                if panel != Panel::Overview {
                    lines.push(phrase(locale,"Last manual observations; not live. Refresh explicitly.",
                        "Últimas observaciones manuales; no son en vivo. Actualiza explícitamente.").into());
                }
                lines
            }
        }
    }
}

#[cfg(all(feature = "diagnostic-ipc", target_os = "linux"))]
mod linux {
    use super::*;
    use ai_ipc::{control::{self, ControlError, Operation, Reply, Request, ResultCode}, linux as transport};

    fn failure(error: ControlError) -> Failure {
        match error {
            ControlError::Io(_) => Failure::Io,
            ControlError::Invalid => Failure::Invalid,
            ControlError::Incompatible => Failure::Incompatible,
            ControlError::Unsupported => Failure::Unsupported,
            ControlError::Timeout => Failure::Timeout,
            ControlError::Identity => Failure::Identity,
            ControlError::Path => Failure::Path,
            // This error is distinct from a validated Unavailable reply.
            ControlError::Unavailable => Failure::Runtime,
        }
    }

    fn observe<T>(op: Operation, reply: Result<Reply, ControlError>, project: impl FnOnce(Reply) -> T) -> Observation<T> {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => return Observation::Failed(failure(error)),
        };
        if let Err(error) = control::validate_reply(op, &reply) {
            return Observation::Failed(failure(error));
        }
        if reply.code == ResultCode::Unavailable as i32 { Observation::Unavailable }
        else { Observation::Value(project(reply)) }
    }

    fn observe_replay(reply: Result<Reply, ControlError>) -> Observation<Replay> {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => return Observation::Failed(failure(error)),
        };
        if let Err(error) = control::validate_reply(Operation::ReplayNext, &reply) {
            return Observation::Failed(failure(error));
        }
        if reply.code == ResultCode::Unavailable as i32 { return Observation::Unavailable; }
        let Some(metadata) = reply.replay else { return Observation::Failed(Failure::Invalid); };
        let next = match metadata.next {
            None => None,
            Some(event) => {
                let state = match event.state.as_str() {
                    "queued" => "queued", "preparing" => "preparing", "model" => "model",
                    "tool_request" => "tool_request", "approval" => "approval",
                    "running_tool" => "running_tool", "completed" => "completed",
                    "failed" => "failed", "cancelled" => "cancelled", "interrupted" => "interrupted",
                    _ => return Observation::Failed(Failure::Invalid),
                };
                Some(ReplayEvent { sequence: event.sequence, timestamp_ms: event.timestamp_ms, state })
            }
        };
        Observation::Value(Replay { acknowledged: metadata.acknowledged, next })
    }

    pub(super) fn capture(dir: &Path, cancelled: &std::sync::atomic::AtomicBool,
        replay_scope: Option<&ReplayScope>) -> Option<DiagnosticSnapshot> {
        use std::sync::atomic::Ordering;
        // Executed on a transient worker, never on a native event loop.
        // Three sequential requests, plus one explicit Audit replay probe if scoped;
        // each uses the existing five-second async session deadline.
        // No resident worker, daemon startup, retries, mutation, replay or fallback.
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            return Some(DiagnosticSnapshot::Observed { ping: Observation::Failed(Failure::Runtime), storage: Observation::Failed(Failure::Runtime),
                owner: Observation::Failed(Failure::Runtime),
                replay: replay_scope.map(|_| Observation::Failed(Failure::Runtime)) });
        };
        runtime.block_on(async {
            if cancelled.load(Ordering::Acquire) { return None; }
            let ping = observe(Operation::Ping, transport::request(dir, Operation::Ping).await, |_| ());
            if cancelled.load(Ordering::Acquire) { return None; }
            let storage = observe(Operation::Status, transport::request(dir, Operation::Status).await,
                |r| Storage { schema: r.schema_version, wal: r.wal_enabled });
            if cancelled.load(Ordering::Acquire) { return None; }
            let owner = observe(Operation::OwnerSummary, transport::request(dir, Operation::OwnerSummary).await,
                |r| Owner { runs: r.owner_runs, interrupted: r.owner_interrupted });
            if cancelled.load(Ordering::Acquire) { return None; }
            let replay = match replay_scope {
                None => None,
                Some(scope) => Some(observe_replay(transport::request_message(dir, Request {
                    operation: Operation::ReplayNext as i32,
                    run_id: scope.run.clone(), client_id: scope.client.clone(),
                }).await)),
            };
            if cancelled.load(Ordering::Acquire) { None }
            else { Some(DiagnosticSnapshot::Observed { ping, storage, owner, replay }) }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn replay_contract_distinguishes_denied_empty_pending_and_malformed() {
            use ai_ipc::control::{ReplayMetadata, ReplayEvent as WireEvent};
            let mut reply = Reply { operation: Operation::ReplayNext as i32,
                code: ResultCode::Unavailable as i32, ..Default::default() };
            assert_eq!(observe_replay(Ok(reply.clone())), Observation::Unavailable);
            reply.code = ResultCode::Ok as i32;
            assert_eq!(observe_replay(Ok(reply.clone())), Observation::Failed(Failure::Invalid));
            reply.replay = Some(ReplayMetadata { acknowledged: 2, next: None });
            assert_eq!(observe_replay(Ok(reply.clone())), Observation::Value(Replay { acknowledged: 2, next: None }));
            reply.replay = Some(ReplayMetadata { acknowledged: 2, next: Some(WireEvent {
                sequence: 3, timestamp_ms: 10, state: "model".into(),
            }) });
            assert_eq!(observe_replay(Ok(reply.clone())), Observation::Value(Replay { acknowledged: 2,
                next: Some(ReplayEvent { sequence: 3, timestamp_ms: 10, state: "model" }) }));
            if let Some(event) = reply.replay.as_mut().and_then(|r| r.next.as_mut()) { event.sequence = 4; }
            assert_eq!(observe_replay(Ok(reply)), Observation::Failed(Failure::Invalid));
            assert_eq!(observe_replay(Err(ControlError::Identity)), Observation::Failed(Failure::Identity));
        }
        #[test]
        fn valid_zero_is_not_unavailable_and_wrong_operation_fails_closed() {
            let reply = Reply { operation: Operation::OwnerSummary as i32, code: ResultCode::Ok as i32, ..Default::default() };
            assert_eq!(observe(Operation::OwnerSummary, Ok(reply.clone()), |r| r.owner_runs), Observation::Value(0));
            assert_eq!(observe(Operation::Status, Ok(reply), |r| r.schema_version), Observation::Failed(Failure::Invalid));
            let unavailable = Reply { operation: Operation::OwnerSummary as i32, code: ResultCode::Unavailable as i32, ..Default::default() };
            assert_eq!(observe(Operation::OwnerSummary, Ok(unavailable), |r| r.owner_runs), Observation::Unavailable);
        }
        #[test]
        fn malformed_counts_and_untrusted_errors_are_not_values() {
            let bad = Reply { operation: Operation::OwnerSummary as i32, code: ResultCode::Ok as i32,
                owner_runs: 1, owner_interrupted: 2, ..Default::default() };
            assert_eq!(observe(Operation::OwnerSummary, Ok(bad), |r| r.owner_runs), Observation::Failed(Failure::Invalid));
            assert_eq!(observe(Operation::Status, Err(ControlError::Identity), |r| r.schema_version), Observation::Failed(Failure::Identity));
        }
        #[test]
        fn ping_requires_a_valid_exact_reply_and_no_payload() {
            let good=Reply{operation:Operation::Ping as i32,code:ResultCode::Ok as i32,..Default::default()};
            assert_eq!(observe(Operation::Ping,Ok(good.clone()),|_|()),Observation::Value(()));
            let bad=Reply{owner_runs:1,..good.clone()};
            assert_eq!(observe(Operation::Ping,Ok(bad),|_|()),Observation::Failed(Failure::Invalid));
            assert_eq!(observe(Operation::Status,Ok(good),|_|()),Observation::Failed(Failure::Invalid));
        }
        #[test]
        fn malformed_status_and_timeout_are_not_values() {
            let bad = Reply { operation: Operation::Status as i32, code: ResultCode::Ok as i32, ..Default::default() };
            assert_eq!(observe(Operation::Status, Ok(bad), |r| r.schema_version), Observation::Failed(Failure::Invalid));
            assert_eq!(observe(Operation::Status, Err(ControlError::Timeout), |r| r.schema_version), Observation::Failed(Failure::Timeout));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<OsString> { values.iter().map(|value| OsString::from(*value)).collect() }
    #[test]
    fn replay_args_are_explicit_bounded_and_do_not_change_old_parser() -> io::Result<()> {
        let base = args(&["fixtures", "--diagnostic-dir", "private"]);
        let (unchanged, scope) = split_replay_args(base.clone())?;
        assert_eq!(unchanged, base);
        assert!(scope.is_none());
        let mut full = base.clone();
        full.extend(args(&["--diagnostic-replay", "run-1", "client_2"]));
        let (rest, scope) = split_replay_args(full)?;
        assert_eq!(rest, base);
        let Some(scope) = scope else { panic!("missing scope"); };
        assert_eq!((scope.run.as_str(), scope.client.as_str()), ("run-1", "client_2"));
        assert_eq!(split_startup_args(rest)?.1, Some(PathBuf::from("private")));
        Ok(())
    }
    #[test]
    fn replay_rejects_missing_dir_repeated_flag_invalid_ids_and_trailing_args() {
        for input in [
            vec!["fixtures", "--diagnostic-replay", "r", "c"],
            vec!["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "r"],
            vec!["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "../r", "c"],
            vec!["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "r", ""],
            vec!["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "r", "c", "extra"],
            vec!["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "--diagnostic-replay", "c"],
        ] { assert!(split_replay_args(args(&input)).is_err()); }
        let mut input = args(&["fixtures", "--diagnostic-dir", "d", "--diagnostic-replay", "r"]);
        input.push(OsString::from("c".repeat(129)));
        assert!(split_replay_args(input).is_err());
    }
    #[test]
    fn replay_metadata_is_only_rendered_in_audit_and_unavailable_is_not_empty() {
        let snapshot = |replay| DiagnosticSnapshot::Observed { ping: Observation::Value(()),
            storage: Observation::Unavailable, owner: Observation::Unavailable, replay: Some(replay) };
        let value = snapshot(Observation::Value(Replay { acknowledged: 0,
            next: Some(ReplayEvent { sequence: 1, timestamp_ms: 9, state: "queued" }) }));
        let audit = value.lines_for(Panel::Audit, Locale::En).join(" ");
        assert!(audit.contains("Acknowledged cursor: 0"));
        assert!(audit.contains("Next sequence: 1"));
        assert!(!value.lines_for(Panel::Overview, Locale::En).join(" ").contains("Next sequence"));
        assert!(!value.lines_for(Panel::Jobs, Locale::En).join(" ").contains("Acknowledged cursor"));
        let empty = snapshot(Observation::Value(Replay { acknowledged: 3, next: None }));
        assert!(empty.lines_for(Panel::Audit, Locale::Es).join(" ").contains("No hay evento pendiente"));
        let unavailable = snapshot(Observation::Unavailable);
        assert!(!unavailable.lines_for(Panel::Audit, Locale::Es).join(" ").contains("No hay evento pendiente"));
        assert!(!unavailable.failed());
        assert!(snapshot(Observation::Failed(Failure::Timeout)).failed());
    }
    #[test]
    fn explicit_final_flag_preserves_existing_session_arguments() -> io::Result<()> {
        let input = args(&["fixtures", "--session-dir", "sessions", "--session-slot", "2"]);
        assert_eq!(split_startup_args(input.clone())?, (input.clone(), None));
        let mut explicit = input.clone();
        explicit.extend(args(&["--diagnostic-dir", "private"]));
        assert_eq!(split_startup_args(explicit)?, (input, Some(PathBuf::from("private"))));
        Ok(())
    }
    #[test]
    fn missing_repeated_or_misplaced_flag_is_rejected() {
        for values in [
            &["fixtures", "--diagnostic-dir"][..],
            &["fixtures", "--diagnostic-dir", ""][..],
            &["fixtures", "--diagnostic-dir", "one", "--diagnostic-dir", "two"][..],
            &["fixtures", "--diagnostic-dir", "one", "--session-dir", "two"][..],
            &["--diagnostic-dir", "one"][..],
        ] { assert!(split_startup_args(args(values)).is_err()); }
    }
    #[test]
    fn partial_observation_preserves_unknown_and_localizes_values() {
        let snap = DiagnosticSnapshot::Observed {
            ping: Observation::Value(()),
            storage: Observation::Value(Storage { schema: 3, wal: false }),
            owner: Observation::Unavailable, replay: None,
        };
        let en = snap.lines(Locale::En);
        let es = snap.lines(Locale::Es);
        assert!(en[1].contains("validated reply"));
        assert!(en[2].contains("schema 3; WAL: disabled"));
        assert!(es[2].contains("esquema 3; WAL: inactivo"));
        assert!(en[3].contains("unavailable (not zero)"));
        assert!(es[3].contains("no disponible"));
        assert!(en[4].contains("not atomic or live"));
    }
    #[test]
    fn observed_zero_and_unknown_are_distinct() {
        let snap = DiagnosticSnapshot::Observed {
            ping: Observation::Failed(Failure::Identity),
            storage: Observation::Failed(Failure::Timeout),
            owner: Observation::Value(Owner { runs: 0, interrupted: 0 }), replay: None,
        };
        let rows = snap.lines(Locale::En);
        assert!(rows[1].contains("peer identity rejected"));
        assert!(rows[2].contains("unknown: deadline exceeded"));
        assert!(rows[3].contains("runs: 0; interrupted: 0"));
        assert!(snap.failed());
        assert!(DiagnosticSnapshot::default().lines(Locale::En)[1].contains("Not requested"));
    }
    #[test]
    fn panel_projections_separate_diagnostics_from_product_records() {
        let snap=DiagnosticSnapshot::Observed{
            ping:Observation::Value(()),storage:Observation::Value(Storage{schema:7,wal:true}),
            owner:Observation::Value(Owner{runs:4,interrupted:2}), replay: None,
        };
        for panel in [Panel::Overview,Panel::Settings,Panel::Security,Panel::Audit,Panel::Agents,Panel::Jobs,Panel::Performance]{
            let en=snap.lines_for(panel,Locale::En).join(" ");
            let es=snap.lines_for(panel,Locale::Es).join(" ");
            assert!(en.contains("validated reply"));assert!(es.contains("respuesta validada"));
            assert_eq!(en.contains("schema 7"),matches!(panel,Panel::Overview|Panel::Settings|Panel::Security|Panel::Audit));
            assert_eq!(en.contains("runs: 4; interrupted: 2"),matches!(panel,Panel::Overview|Panel::Agents|Panel::Jobs|Panel::Audit));
            if panel!=Panel::Overview{assert!(en.contains("not live"));}
        }
        assert!(snap.lines_for(Panel::Providers,Locale::En).is_empty());
        assert!(snap.lines_for(Panel::Cluster,Locale::En).is_empty());
        assert!(!snap.failed());
    }
    #[test]
    fn failed_ping_does_not_erase_independent_observations() {
        let snap=DiagnosticSnapshot::Observed{
            ping:Observation::Failed(Failure::Timeout),storage:Observation::Unavailable,
            owner:Observation::Value(Owner{runs:0,interrupted:0}), replay: None,
        };
        let rows=snap.lines_for(Panel::Jobs,Locale::En).join(" ");
        assert!(rows.contains("deadline exceeded"));assert!(rows.contains("runs: 0; interrupted: 0"));
        assert!(snap.failed());assert!(rows.contains("not task, agent or schedule status"));
    }
    #[cfg(not(all(feature = "diagnostic-ipc", target_os = "linux")))]
    #[test]
    fn unsupported_build_does_not_inspect_path() {
        assert_eq!(DiagnosticSnapshot::capture(Path::new("/nonexistent/diagnostic"), &std::sync::atomic::AtomicBool::new(false)), Some(DiagnosticSnapshot::Unsupported));
    }
}
