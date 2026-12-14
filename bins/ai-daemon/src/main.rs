//! Foreground daemon and opt-in Linux diagnostic IPC. Offline maintenance
//! commands require the same exclusive directory lease as serve.
#[cfg(target_os = "linux")]
mod catalog;
#[cfg(target_os = "linux")]
mod diagnostic;
#[cfg(target_os = "linux")]
mod history;
#[cfg(target_os = "linux")]
mod inventory;
mod maintenance_clock;
#[cfg(target_os = "linux")]
mod operational_log;
#[cfg(target_os = "linux")]
mod preferences;
#[cfg(target_os = "linux")]
mod sessions;
mod stop_signals;
#[cfg(target_os = "linux")]
mod storage_diagnostic;
mod supervisor;
use ai_domain::{ClientId, JobId, OwnerId, RunId, product};
use ai_persistence::{
    CheckJobState, CheckRecoveryPreview, CheckWindow, FixtureSnapshotReceipt, Instance, StoreError,
    restore_new, restore_reviewed_fixture, review_fixture_snapshot,
};
use std::{
    env,
    ffi::OsString,
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const HELP: &str = "ai-daemon (F01 foundation; Linux diagnostic IPC opt-in)\n\nUSAGE:\n  ai-daemon init <private-data-directory>\n  ai-daemon bootstrap <private-data-directory> (create or open current schema; no upgrade)\n  ai-daemon serve <private-data-directory>\n  ai-daemon lab-supervise-maintenance <private-data-directory> (explicit fixed-job batch)\n  ai-daemon lab-supervise-scheduled-maintenance <private-data-directory> (fixed batch, one bounded future-window wait)\n  ai-daemon status <private-data-directory>\n  ai-daemon serve-ipc <private-data-directory> (Linux lab)\n  ai-daemon lab-recover-ipc-socket <private-data-directory> --confirm (Linux offline)\n  ai-daemon ipc-ping <private-data-directory> (Linux lab)\n  ai-daemon ipc-status <private-data-directory> (Linux lab)\n  ai-daemon bind-local-owner <private-data-directory> <owner> (Linux offline, explicit)\n  ai-daemon ipc-owner-summary <private-data-directory> (Linux read-only)\n  ai-daemon grant-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon revoke-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon ack-local-replay <private-data-directory> <run> <client> <sequence> (Linux offline)\n  ai-daemon ipc-replay-next <private-data-directory> <run> <client> (Linux read-only)\n  ai-daemon lab-create-chat <dir> <chat> [--title-stdin] (Linux offline)\n  ai-daemon lab-rename-chat <dir> <chat> (Linux offline, UTF-8 stdin)\n  ai-daemon lab-append-message <dir> <chat> <message> <user|assistant> (Linux offline, UTF-8 stdin)\n  ai-daemon lab-list-chats <dir> [after-chat] (Linux offline)\n  ai-daemon lab-read-messages <dir> <chat> <after-seq> (Linux offline)\n  ai-daemon lab-delete-chat <dir> <chat> --confirm (Linux offline)\n  ai-daemon lab-create-session <dir> <session> <chat> (Linux offline)\n  ai-daemon lab-close-session <dir> <session> (Linux offline)\n  ai-daemon lab-list-sessions <dir> [after-session] (Linux offline)\n  ai-daemon lab-provider-session <dir> <session> (Linux offline, metadata only)\n  ai-daemon lab-list-provider-sessions <dir> [after-session] (Linux offline, metadata only)\n  ai-daemon lab-run-session <dir> <run> (Linux offline, read-only reference)\n  ai-daemon lab-create-workspace <dir> <workspace> (Linux offline)\n  ai-daemon lab-create-project <dir> <project> <workspace> (Linux offline)\n  ai-daemon lab-rename-project <dir> <project> <display-name> (Linux offline)\n  ai-daemon lab-bind-project <dir> <chat> <project> (Linux offline)\n  ai-daemon lab-retire-workspace <dir> <workspace> --confirm (Linux offline)\n  ai-daemon lab-retire-project <dir> <project> --confirm (Linux offline)\n  ai-daemon lab-list-workspaces <dir> [after-workspace] (Linux offline)\n  ai-daemon lab-list-projects <dir> <workspace> [after-project] (Linux offline)\n  ai-daemon lab-chat-project <dir> <chat> (Linux offline)\n  ai-daemon lab-session-project <dir> <session> (Linux offline)\n  ai-daemon lab-list-installed-models <dir> [<after-model> <after-revision>] (Linux offline, metadata only)\n  ai-daemon lab-list-attachment-refs <dir> <workspace|project|session> <id> [after-attachment] (Linux offline, metadata only)\n  ai-daemon lab-preferences <dir> <global|workspace|project|session> <id> (Linux offline)\n  ai-daemon lab-apply-preferences <dir> <global|workspace|project|session> <id> <system|light|dark|keep|inherit> <en|es|keep|inherit>\n  ai-daemon lab-set-preference <dir> <global|workspace|project|session> <id> <theme|language> <value> (Linux offline)\n  ai-daemon lab-clear-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon lab-resolve-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon upgrade <private-data-directory>\n  ai-daemon policy <private-data-directory>\n  ai-daemon set-autostart <private-data-directory> <on|off>\n  ai-daemon replay <private-data-directory> <owner> <run> <client> <limit>\n  ai-daemon ack <private-data-directory> <owner> <run> <client> <sequence>\n  ai-daemon check <private-data-directory>\n  ai-daemon lab-storage-diagnose <private-data-directory> [private-backup-directory] (Linux, observation only)\n  ai-daemon queue-check-job <private-data-directory> <job>\n  ai-daemon lab-schedule-check-job <dir> <job> <not-before-utc-ms> <expires-utc-ms>\n  ai-daemon lab-expire-check-windows <dir> (up to 128)\n  ai-daemon run-check-job <private-data-directory> <job>\n  ai-daemon check-job-status <private-data-directory> <job>\n  ai-daemon cancel-check-job <private-data-directory> <job>\n  ai-daemon recover-check-jobs <private-data-directory>\n  ai-daemon lab-preview-check-recovery <dir> <job> (read-only)\n  ai-daemon lab-recover-check-job <dir> <job> <started-ms> <updated-ms> <history-seq> --confirm\n  ai-daemon lab-check-job-history <private-data-directory> <job> (offline)\n  ai-daemon lab-check-job-summary <private-data-directory> (offline)\n  ai-daemon lab-check-queue <private-data-directory> (offline, read-only snapshot)\n  ai-daemon lab-list-check-jobs <private-data-directory> [after-job] (offline, 16 per page)\n  ai-daemon lab-backup-preflight <private-data-directory> (offline, SQLite counts only)\n  ai-daemon lab-backup-content-preflight <private-data-directory> <max-refs> <max-verify-bytes> (Linux offline diagnostic)\n  ai-daemon lab-backup-rotation-preview (bounded fixture JSON stdin; no deletion)\n  ai-daemon lab-backup <private-data-directory> <new-backup-file> (non-sensitive fixtures only)\n  ai-daemon lab-review-backup <trusted-backup-file>\n  ai-daemon lab-restore-reviewed <trusted-backup-file> <empty-private-data-directory> <schema> <bytes> <sha256>\n  ai-daemon lab-restore <trusted-backup-file> <empty-private-data-directory>\n  ai-daemon lab-audit-restore <current-authority-dir> <isolated-candidate-dir> (Linux offline, metadata only)\n  ai-daemon lab-audit-restore-content <current-authority-dir> <isolated-candidate-dir> (Linux offline, metadata only)\n\nDirectories must already exist and be private. Maintenance is offline only. Autostart is a stored preference, not OS activation. Backup/restore are unencrypted LAB operations for non-sensitive fixtures only.\n";

fn now_ms() -> Result<u64, StoreError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StoreError::IntegerRange)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| StoreError::IntegerRange)
}
fn parse_id<K>(raw: &OsString) -> Result<ai_domain::Id<K>, StoreError> {
    ai_domain::Id::parse(raw.to_str().ok_or(StoreError::InvalidEvent)?)
        .map_err(|_| StoreError::InvalidEvent)
}
fn parse_number<T: std::str::FromStr>(raw: &OsString) -> Result<T, StoreError> {
    raw.to_str()
        .ok_or(StoreError::IntegerRange)?
        .parse()
        .map_err(|_| StoreError::IntegerRange)
}
fn parse_sha256(raw: &OsString) -> Result<[u8; 32], StoreError> {
    let digest = raw.to_str().ok_or(StoreError::SnapshotReceiptMismatch)?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(StoreError::SnapshotReceiptMismatch);
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16)
            .map_err(|_| StoreError::SnapshotReceiptMismatch)?;
    }
    Ok(hash)
}
fn print_fixture_receipt(receipt: FixtureSnapshotReceipt) {
    let sha256 = receipt
        .sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    println!(
        "schema={} bytes={} sha256={} fixture_only=true",
        receipt.schema, receipt.bytes, sha256
    );
}

async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if history::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if sessions::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if catalog::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if preferences::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if inventory::run(args).await? {
        return Ok(true);
    }
    match args {
        [] => print!("{HELP}"),
        [cmd] if cmd == "--help" => print!("{HELP}"),
        [cmd] if cmd == "--version" => println!("ai-daemon {}", env!("CARGO_PKG_VERSION")),
        [cmd, dir] if cmd == "init" => {
            let db = Instance::initialize(Path::new(dir)).await?;
            db.close().await;
            println!("initialized");
        }
        [cmd, dir] if cmd == "bootstrap" => {
            let (db, startup) = Instance::open_or_initialize(Path::new(dir)).await?;
            db.close().await;
            let name = match startup {
                ai_persistence::StartupState::Created => "created",
                ai_persistence::StartupState::Existing => "opened",
            };
            println!(
                "storage={name} schema={}",
                ai_persistence::CURRENT_SCHEMA_VERSION
            );
        }
        [cmd, dir] if cmd == "upgrade" => {
            Instance::upgrade(Path::new(dir)).await?;
            println!(
                "schema upgraded to {}",
                ai_persistence::CURRENT_SCHEMA_VERSION
            );
        }
        [cmd, dir] if cmd == "policy" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.product_preferences().await;
            db.close().await;
            let prefs = result?;
            println!(
                "name={} distribution={} license={}",
                product::NAME,
                product::DISTRIBUTION,
                product::LICENSE
            );
            println!(
                "codex={} claude={} local_git_default={}",
                product::CODEX_MODE,
                product::CLAUDE_MODE,
                product::LOCAL_GIT_DEFAULT
            );
            println!(
                "api_budget_eur={} billable_api={} paid_fallback={} auto_push={}",
                product::ADDITIONAL_API_BUDGET_EUR,
                product::BILLABLE_API_ENABLED,
                product::AUTO_PAID_FALLBACK,
                product::AUTO_PUSH
            );
            println!(
                "connectors={} external_write_confirmation={} history={}",
                product::CONNECTOR_POLICY,
                product::EXTERNAL_WRITE_CONFIRMATION,
                product::HISTORY_RETENTION
            );
            println!(
                "backups_required={} target={} encryption_required={} exclude_secrets={} implementation=unavailable",
                product::BACKUPS_ENABLED_REQUIRED,
                product::BACKUP_TARGET,
                product::BACKUP_ENCRYPTION_REQUIRED,
                product::BACKUP_EXCLUDE_SECRETS
            );
            println!(
                "autostart_configurable={} autostart_requested={} autostart_activation=unavailable continue_tasks_required={}",
                product::AUTOSTART_CONFIGURABLE,
                prefs.autostart_requested,
                product::CONTINUE_ACTIVE_TASKS_ON_UI_CLOSE
            );
        }
        [cmd, dir, value] if cmd == "set-autostart" => {
            let requested = match value.to_str() {
                Some("on") => true,
                Some("off") => false,
                _ => return Ok(false),
            };
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.set_autostart_preference(requested).await;
            db.close().await;
            result?;
            println!("autostart preference saved; no OS service changed");
        }
        [cmd, dir, owner, run, client, number] if cmd == "replay" || cmd == "ack" => {
            let owner: OwnerId = parse_id(owner)?;
            let run: RunId = parse_id(run)?;
            let client: ClientId = parse_id(client)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if cmd == "ack" {
                    db.acknowledge(&owner, &run, &client, parse_number(number)?)
                        .await?;
                    println!("acknowledged");
                } else {
                    for record in db
                        .replay_for(&owner, &run, &client, parse_number(number)?)
                        .await?
                    {
                        println!(
                            "sequence={} timestamp_ms={} state={:?}",
                            record.event.sequence(),
                            record.event.timestamp_ms(),
                            record.event.state()
                        );
                    }
                }
                Ok::<(), StoreError>(())
            }
            .await;
            db.close().await;
            result?;
        }
        [cmd, dir] if cmd == "status" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.status().await;
            db.close().await;
            let status = result?;
            println!(
                "schema={} wal={} runs={} interrupted={}",
                status.schema_version,
                status.wal_enabled,
                status.run_count,
                status.interrupted_count
            );
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "lab-storage-diagnose" => {
            storage_diagnostic::report(Path::new(dir), None)?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, target] if cmd == "lab-storage-diagnose" => {
            storage_diagnostic::report(Path::new(dir), Some(Path::new(target)))?;
        }
        [cmd, dir] if cmd == "check" => {
            Instance::check(Path::new(dir)).await?;
            println!("database integrity check passed (offline)");
        }
        [cmd, dir, job, start, end] if cmd == "lab-schedule-check-job" => {
            let id: JobId = parse_id(job)?;
            let window = CheckWindow {
                not_before_ms: parse_number(start)?,
                expires_ms: parse_number(end)?,
            };
            let created = now_ms()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.schedule_check_job(&id, created, window).await;
            db.close().await;
            result?;
            println!("state=queued scheduled=true; no dispatch");
        }
        [cmd, dir] if cmd == "lab-expire-check-windows" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                let now = now_ms()?;
                let count = db.expire_check_windows(now).await?;
                let remaining = db.has_expired_check_windows(now).await?;
                Ok::<_, StoreError>((count, remaining))
            }
            .await;
            db.close().await;
            let (count, remaining) = result?;
            println!("expired_cancelled={count} expired_remaining={remaining}");
        }
        [cmd, dir, job]
            if cmd == "queue-check-job"
                || cmd == "run-check-job"
                || cmd == "check-job-status"
                || cmd == "cancel-check-job" =>
        {
            let id: JobId = parse_id(job)?;
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if cmd == "queue-check-job" {
                    db.queue_check_job(&id, now_ms()?).await?;
                    println!("state=queued");
                } else if cmd == "run-check-job" {
                    let mut clock = maintenance_clock::ClockGuard::new();
                    clock.sample()?;
                    let state = db
                        .run_check_job_guarded(&id, |utc| clock.observe(utc))
                        .await?;
                    println!("state={}", state.as_str());
                    if state != CheckJobState::Passed {
                        return Err(StoreError::JobCheckFailed);
                    }
                } else if cmd == "cancel-check-job" {
                    db.cancel_check_job(&id, now_ms()?).await?;
                    println!("state=cancelled cancel_reason=operator");
                } else {
                    let status = db
                        .check_job_status(&id)
                        .await?
                        .ok_or(StoreError::JobTransition)?;
                    println!(
                        "state={} created_ms={} updated_ms={} started_ms={}",
                        status.state.as_str(),
                        status.created_ms,
                        status.updated_ms,
                        status
                            .started_ms
                            .map_or_else(|| "none".to_owned(), |v| v.to_string())
                    );
                    if let Some(reason) = status.cancel_reason {
                        println!("cancel_reason={}", reason.as_str());
                    }
                    if let Some(window) = db.check_job_window(&id).await? {
                        let eligibility = if status.state == CheckJobState::Queued {
                            window.eligibility(now_ms()?)
                        } else {
                            "terminal_or_running"
                        };
                        println!(
                            "not_before_ms={} expires_ms={} window={eligibility}",
                            window.not_before_ms, window.expires_ms
                        );
                    }
                }
                Ok::<(), StoreError>(())
            }
            .await;
            db.close().await;
            result?;
        }
        [cmd, dir, job] if cmd == "lab-check-job-history" => {
            let id: JobId = parse_id(job)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.check_job_history(&id).await;
            db.close().await;
            for event in result?.ok_or(StoreError::JobTransition)? {
                println!(
                    "seq={} source={} state={} recorded_ms={} started_ms={}",
                    event.seq,
                    event.source.as_str(),
                    event.state.as_str(),
                    event.recorded_ms,
                    event
                        .started_ms
                        .map_or_else(|| "none".to_owned(), |v| v.to_string())
                );
            }
        }
        [cmd, dir] if cmd == "lab-check-queue" => {
            let at = now_ms()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.check_queue_snapshot(at).await;
            db.close().await;
            let q = result?;
            println!(
                "observed_ms={} queued_total={} eligible={} future={} expired={} running={}",
                q.observed_ms, q.queued_total, q.eligible, q.future, q.expired, q.running
            );
            println!(
                "next_due={} next_window_ms={}",
                q.next_due.as_ref().map_or("none", JobId::as_str),
                q.next_window_ms
                    .map_or_else(|| "none".to_owned(), |v| v.to_string())
            );
        }
        [cmd, dir] if cmd == "lab-check-job-summary" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.summarize_check_jobs().await;
            db.close().await;
            let summary = result?;
            println!(
                "queued={} running={} passed={} failed={} cancelled={} unknown={}",
                summary.queued,
                summary.running,
                summary.passed,
                summary.failed,
                summary.cancelled,
                summary.unknown
            );
        }
        [cmd, dir, ..] if cmd == "lab-list-check-jobs" && args.len() <= 3 => {
            let after: Option<JobId> = args.get(2).map(parse_id).transpose()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.list_check_jobs(after.as_ref(), 16).await;
            db.close().await;
            let page = result?;
            for record in page.records {
                println!(
                    "job={} state={} created_ms={} updated_ms={} started_ms={} cancel_reason={}",
                    record.id.as_str(),
                    record.job.state.as_str(),
                    record.job.created_ms,
                    record.job.updated_ms,
                    record
                        .job
                        .started_ms
                        .map_or_else(|| "none".to_owned(), |v| v.to_string()),
                    record
                        .job
                        .cancel_reason
                        .map_or("none", |reason| reason.as_str())
                );
            }
            // Prefix distinguishes an empty next cursor from a valid ID such as 'none'.
            if let Some(next) = page.next {
                println!("next_job={}", next.as_str());
            } else {
                println!("end_of_page=true");
            }
        }
        [cmd, dir, job] if cmd == "lab-preview-check-recovery" => {
            let id: JobId = parse_id(job)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.preview_check_recovery(&id).await;
            db.close().await;
            match result? {
                Some(p) => println!(
                    "recovery_candidate=true job={} started_ms={} updated_ms={} history_seq={} target=unknown",
                    p.job.as_str(),
                    p.started_ms,
                    p.updated_ms,
                    p.history_seq,
                ),
                None => println!("recovery_candidate=false"),
            }
        }
        [cmd, dir, job, started, updated, sequence, confirmation]
            if cmd == "lab-recover-check-job" && confirmation == "--confirm" =>
        {
            let expected = CheckRecoveryPreview {
                job: parse_id(job)?,
                started_ms: parse_number(started)?,
                updated_ms: parse_number(updated)?,
                history_seq: parse_number(sequence)?,
            };
            let at = now_ms()?;
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = db.recover_check_job_exact(&expected, at).await;
            db.close().await;
            let receipt = result?;
            println!(
                "job={} state=unknown recorded_ms={} history_seq={} replayed=false",
                expected.job.as_str(),
                receipt.recorded_ms,
                receipt.history_seq,
            );
        }
        [cmd, dir] if cmd == "recover-check-jobs" => {
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = db.recover_check_jobs(now_ms()?).await;
            db.close().await;
            println!("unknown_maintenance_jobs={}", result?);
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "serve-ipc" => diagnostic::serve(Path::new(dir)).await?,
        #[cfg(target_os = "linux")]
        [cmd, dir, confirm] if cmd == "lab-recover-ipc-socket" && confirm == "--confirm" => {
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            // Hold the cooperative instance lease during the probe and unlink.
            let db = Instance::open(&dir).await?;
            let result = ai_ipc::linux::remove_abandoned_socket(&dir).await;
            db.close().await;
            println!("abandoned_socket_removed={}", result?);
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "ipc-ping" => {
            diagnostic::client(Path::new(dir), ai_ipc::control::Operation::Ping).await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "ipc-status" => {
            diagnostic::client(Path::new(dir), ai_ipc::control::Operation::Status).await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "ipc-owner-summary" => {
            diagnostic::client(Path::new(dir), ai_ipc::control::Operation::OwnerSummary).await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, owner] if cmd == "bind-local-owner" => {
            let owner: OwnerId = parse_id(owner)?;
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            let uid = ai_ipc::linux::local_uid()?;
            let db = Instance::open(&dir).await?;
            let result = db.bind_local_owner(uid, &owner).await;
            db.close().await;
            result?;
            println!("local owner bound; no external permissions granted");
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, run, client] if cmd == "grant-replay" || cmd == "revoke-replay" => {
            let run: RunId = parse_id(run)?;
            let client: ClientId = parse_id(client)?;
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            let uid = ai_ipc::linux::local_uid()?;
            let db = Instance::open(&dir).await?;
            let result = if cmd == "grant-replay" {
                db.grant_replay(uid, &run, &client).await
            } else {
                db.revoke_replay(uid, &run, &client).await
            };
            db.close().await;
            result?;
            println!("local replay policy updated; client label is not a credential");
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, run, client] if cmd == "ipc-replay-next" => {
            diagnostic::replay(
                Path::new(dir),
                &parse_id::<ai_domain::Run>(run)?,
                &parse_id::<ai_domain::Client>(client)?,
            )
            .await?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, run, client, sequence] if cmd == "ack-local-replay" => {
            let run: RunId = parse_id(run)?;
            let client: ClientId = parse_id(client)?;
            let sequence = parse_number(sequence)?;
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            let uid = ai_ipc::linux::local_uid()?;
            let db = Instance::open(&dir).await?;
            let result = db
                .acknowledge_local_replay(uid, &run, &client, sequence)
                .await;
            db.close().await;
            result?;
            println!("local replay acknowledged");
        }
        #[cfg(not(target_os = "linux"))]
        [cmd, _]
            if cmd == "serve-ipc"
                || cmd == "ipc-ping"
                || cmd == "ipc-status"
                || cmd == "ipc-owner-summary" =>
        {
            eprintln!("Diagnostic IPC unavailable on this platform; no fallback.");
            return Ok(false);
        }
        [cmd, dir]
            if cmd == "lab-supervise-maintenance"
                || cmd == "lab-supervise-scheduled-maintenance" =>
        {
            supervisor::supervise(Path::new(dir), cmd == "lab-supervise-scheduled-maintenance")
                .await?
        }
        [cmd, dir] if cmd == "lab-maintenance-worker" => {
            supervisor::worker(Path::new(dir), false).await?
        }
        [cmd, dir, flag] if cmd == "lab-maintenance-worker" && flag == "--wait-window" => {
            supervisor::worker(Path::new(dir), true).await?
        }
        [cmd, dir] if cmd == "serve" => {
            let mut signals = stop_signals::StopSignals::register()?;
            if signals.stop_pending().await {
                return Ok(true);
            }
            let (db, _) = Instance::open_or_initialize(Path::new(dir)).await?;
            let result = async {
                if signals.stop_pending().await {
                    return Ok(());
                }
                let report = db.recover_interrupted(now_ms()?).await?;
                if signals.stop_pending().await {
                    return Ok(());
                }
                println!(
                    "ready (no IPC); recovered={} unknown_maintenance_jobs={}",
                    report.interrupted, report.unknown_maintenance_jobs
                );
                signals.wait().await;
                Ok::<(), StoreError>(())
            }
            .await;
            db.close().await;
            result?;
            println!("stopped");
        }
        [cmd, dir] if cmd == "lab-backup-preflight" => {
            let report = Instance::backup_preflight(Path::new(dir)).await?;
            println!(
                "schema={} sqlite_allocated_bytes={} cas=unknown fixture_blocked={} backup_authorized=false",
                report.sqlite_schema, report.sqlite_allocated_bytes, report.fixture_blocked
            );
            for table in report.tables {
                println!("table={} rows={}", table.table, table.rows);
            }
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, max_refs, max_bytes] if cmd == "lab-backup-content-preflight" => {
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            let uid = ai_ipc::linux::local_uid()?;
            let report = Instance::backup_content_preflight(
                &dir,
                uid,
                ai_persistence::CasAuditLimits {
                    max_entries: parse_number(max_refs)?,
                    max_verify_bytes: parse_number(max_bytes)?,
                },
            )
            .await?;
            println!(
                "schema={} candidate_refs={} excluded_refs={} unique_blobs={} expected_bytes={} verified_blobs={} missing_blobs={} corrupt_blobs={} all_candidates_verified={} backup_authorized=false",
                report.sqlite.sqlite_schema,
                report.candidate_refs,
                report.excluded_refs,
                report.unique_blobs,
                report.expected_bytes,
                report.verified_blobs,
                report.missing_blobs,
                report.corrupt_blobs,
                report.all_candidates_verified()
            );
            if !report.all_candidates_verified() {
                return Err(StoreError::BackupInventoryUnavailable.into());
            }
        }
        [cmd] if cmd == "lab-backup-rotation-preview" => {
            use std::io::Read;
            let mut input = Vec::new();
            std::io::stdin()
                .lock()
                .take((ai_persistence::MAX_ROTATION_BYTES + 1) as u64)
                .read_to_end(&mut input)?;
            let report = ai_persistence::preview_lab_rotation(&input)?;
            println!(
                "daily_covered={} weekly_covered={} coverage_complete={} deletion_authorized=false",
                report.daily_covered, report.weekly_covered, report.coverage_complete
            );
            for entry in report.entries {
                println!(
                    "id={} daily={} weekly={} protected={} claimed_verified={} review_candidate={}",
                    entry.id,
                    entry.daily,
                    entry.weekly,
                    entry.protected,
                    entry.claimed_verified,
                    entry.review_candidate
                );
            }
        }
        [cmd, dir, file] if cmd == "lab-backup" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.export_fixture_snapshot(Path::new(file)).await;
            db.close().await;
            let receipt = result?;
            println!("unencrypted LAB snapshot created");
            print_fixture_receipt(receipt);
        }
        [cmd, file] if cmd == "lab-review-backup" => {
            print_fixture_receipt(review_fixture_snapshot(Path::new(file)).await?);
        }
        [cmd, file, dir, schema, bytes, sha256] if cmd == "lab-restore-reviewed" => {
            let receipt = FixtureSnapshotReceipt {
                schema: parse_number(schema)?,
                bytes: parse_number(bytes)?,
                sha256: parse_sha256(sha256)?,
            };
            restore_reviewed_fixture(Path::new(file), Path::new(dir), receipt).await?;
            println!(
                "Reviewed LAB snapshot restored to isolated database; pending work quarantined"
            );
        }
        #[cfg(target_os = "linux")]
        [cmd, authority, candidate] if cmd == "lab-audit-restore" => {
            let authority = ai_ipc::linux::checked_directory(Path::new(authority))?;
            let candidate = ai_ipc::linux::checked_directory(Path::new(candidate))?;
            if authority == candidate {
                return Err(StoreError::RestoreAuditUnavailable.into());
            }
            let uid = ai_ipc::linux::local_uid()?;
            let mut current = Instance::open(&authority).await?;
            let mut staged = Instance::open(&candidate).await?;
            let result = async {
                if current.local_owner_summary(uid).await?.is_none()
                    || staged.local_owner_summary(uid).await?.is_none()
                {
                    return Err(StoreError::RestoreAuditUnavailable);
                }
                current.audit_restore_candidate(&mut staged).await
            }
            .await;
            staged.close().await;
            current.close().await;
            let report = result?;
            println!(
                "missing_terminal={} unexpected_terminal={} stale_preferences={} active_grants={} pending_jobs={} job_terminal_mismatches={} run_terminal_mismatches={} run_history_mismatches={} job_history_mismatches={} missing_preferences={} unfinished_runs={} autostart_requested={} metadata_clear={} restore_authorized=false",
                report.missing_terminal,
                report.unexpected_terminal,
                report.stale_preferences,
                report.active_grants,
                report.pending_jobs,
                report.job_terminal_mismatches,
                report.run_terminal_mismatches,
                report.run_history_mismatches,
                report.job_history_mismatches,
                report.missing_preferences,
                report.unfinished_runs,
                report.autostart_requested,
                report.metadata_clear()
            );
            if !report.metadata_clear() {
                return Err(StoreError::RestoreAuditUnavailable.into());
            }
        }
        #[cfg(target_os = "linux")]
        [cmd, authority, candidate] if cmd == "lab-audit-restore-content" => {
            let authority = ai_ipc::linux::checked_directory(Path::new(authority))?;
            let candidate = ai_ipc::linux::checked_directory(Path::new(candidate))?;
            if authority == candidate {
                return Err(StoreError::RestoreAuditUnavailable.into());
            }
            let uid = ai_ipc::linux::local_uid()?;
            let mut current = Instance::open(&authority).await?;
            let staged = Instance::open(&candidate).await;
            let result = match staged {
                Ok(mut staged) => {
                    let result = current.audit_restore_content(&mut staged, uid).await;
                    staged.close().await;
                    result
                }
                Err(error) => Err(error),
            };
            current.close().await;
            let report = result?;
            println!(
                "missing_suppressions={} resurrected={} changed={} candidate_only={} authority_only_live={} metadata_clear={} restore_authorized=false",
                report.missing_suppressions,
                report.resurrected,
                report.changed,
                report.candidate_only,
                report.authority_only_live,
                report.metadata_clear()
            );
            if !report.metadata_clear() {
                return Err(StoreError::RestoreAuditUnavailable.into());
            }
        }
        [cmd, file, dir] if cmd == "lab-restore" => {
            restore_new(Path::new(file), Path::new(dir)).await?;
            println!(
                "LAB snapshot restored to new database; pending work quarantined, replay revoked, autostart disabled if present"
            );
        }
        _ => return Ok(false),
    }
    Ok(true)
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match run(&args).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("Invalid arguments. See ai-daemon --help.");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("ai-daemon: {error}");
            ExitCode::FAILURE
        }
    }
}
