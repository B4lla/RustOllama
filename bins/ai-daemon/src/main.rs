//! Foreground daemon and opt-in Linux diagnostic IPC. Offline maintenance
//! commands require the same exclusive directory lease as serve.
#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
mod browser_serve;
#[cfg(target_os = "linux")]
mod canonical_metadata;
#[cfg(target_os = "linux")]
mod canonical_storage;
#[cfg(target_os = "linux")]
mod catalog;
#[cfg(all(target_os = "linux", feature = "claude-profile-lab"))]
mod claude_profiles;
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
mod claude_read;
#[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
mod codex_runtime_cli;
#[cfg(target_os = "linux")]
mod diagnostic;
#[cfg(target_os = "linux")]
mod history_ipc;
#[cfg(target_os = "linux")]
mod preferences_ipc;
#[cfg(target_os = "linux")]
mod workbench_ipc;
#[cfg(target_os = "linux")]
use ai_daemon::agent_catalog;
#[cfg(any(
    all(windows, feature = "windows-cas-backup-lab"),
    all(target_os = "linux", feature = "linux-cas-backup-lab")
))]
mod cas_backup;
#[cfg(all(target_os = "linux", feature = "f24-experiments"))]
mod f24_startup;
#[cfg(target_os = "linux")]
mod history;
#[cfg(target_os = "linux")]
mod local_subagent;
#[cfg(target_os = "linux")]
mod local_subagent_context;
mod maintenance_clock;
#[cfg(target_os = "linux")]
mod operational_log;
#[cfg(target_os = "linux")]
mod preferences;
#[cfg(target_os = "linux")]
mod remote_subagent;
#[cfg(target_os = "linux")]
mod rpc_preview;
#[cfg(target_os = "linux")]
mod rpc_profiles;
#[cfg(feature = "scheduler-local-service-lab")]
mod scheduler_lab;
#[cfg(all(target_os = "linux", feature = "linux-scheduler-project-view"))]
mod scheduler_project_view;
#[cfg(target_os = "linux")]
mod sessions;
mod stop_signals;
#[cfg(target_os = "linux")]
mod storage_diagnostic;
#[cfg(target_os = "linux")]
mod subagents;
mod supervisor;
use ai_domain::{ClientId, JobId, OwnerId, RunId, product};
use ai_persistence::{
    CHECK_BATCH_LIMIT, CheckAdmission, CheckInventory, CheckJobState, CheckQueueSnapshot,
    CheckWindow, Instance, StoreError, restore_new,
};
use std::{
    env,
    ffi::OsString,
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const HELP: &str = "ai-daemon (F01 foundation; Linux diagnostic IPC opt-in)\n\nUSAGE:\n  ai-daemon init <private-data-directory>\n  ai-daemon serve <private-data-directory>\n  ai-daemon lab-supervise-maintenance <private-data-directory> (explicit fixed-job batch)\n  ai-daemon lab-supervise-scheduled-maintenance <private-data-directory> (fixed batch, one bounded future-window wait)\n  ai-daemon status <private-data-directory>\n  ai-daemon lab-cas-backup-help (opt-in CAS backup laboratory)\n  ai-daemon lab-scheduler --help (opt-in scheduler-local-service-lab; separate private roots)\n  ai-daemon lab-project-scheduler <data> <scheduler-root> <project> jobs|occurrences|history ... (Linux opt-in, metadata only)\n  ai-daemon serve-ipc <private-data-directory> (Linux lab)\n  ai-daemon lab-serve-preferences <dir> <global|workspace|project|session> <id> --confirm-scope (Linux lab, appearance only)\n  ai-daemon lab-serve-workbench <dir> <chat[,chat...]> <global|workspace|project|session> <id> --confirm-scopes|--confirm-scopes-chat-admin (Linux lab, shared lease)\n  ai-daemon lab-serve-history <dir> <chat> --confirm-local-owner (Linux, one chat)\n  ai-daemon lab-serve-history <dir> <chat> --confirm-chat-admin (explicit lifecycle grant)\n  ai-daemon lab-history-describe <dir> <chat>\n  ai-daemon lab-history-create <dir> <chat> --confirm (title stdin)\n  ai-daemon lab-history-rename <dir> <chat> <expected-title|--untitled> <expected-last-seq> --confirm (title stdin)\n  ai-daemon lab-history-delete <dir> <chat> <expected-title|--untitled> <expected-last-seq> --confirm (logical deletion)\n  ai-daemon lab-history-read <dir> <chat> <after-seq>\n  ai-daemon lab-history-append <dir> <chat> <message-id> --confirm (UTF-8 stdin, save only)\n  ai-daemon lab-serve-browser <dir> <model-sha> <tokenizer-sha> <template-tools-sha> (Linux browser-session-lab)\n  ai-daemon lab-browser-request <dir> attach <session> (Linux browser-session-lab)\n  ai-daemon lab-browser-request <dir> <handle> <seq> <revision> <op> [args] (Linux browser-session-lab)\n  ai-daemon lab-recover-ipc-socket <private-data-directory> --confirm (Linux offline)\n  ai-daemon ipc-ping <private-data-directory> (Linux lab)\n  ai-daemon ipc-status <private-data-directory> (Linux lab)\n  ai-daemon bind-local-owner <private-data-directory> <owner> (Linux offline, explicit)\n  ai-daemon ipc-owner-summary <private-data-directory> (Linux read-only)\n  ai-daemon grant-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon revoke-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon ack-local-replay <private-data-directory> <run> <client> <sequence> (Linux offline)\n  ai-daemon ipc-replay-next <private-data-directory> <run> <client> (Linux read-only)\n  ai-daemon lab-create-chat <dir> <chat> (Linux offline)\n  ai-daemon lab-create-named-chat <dir> <chat> (Linux offline, UTF-8 title stdin, no newline)\n  ai-daemon lab-rename-chat <dir> <chat> (Linux offline, UTF-8 title stdin, no newline)\n  ai-daemon lab-list-named-chats <dir> [after-chat] (Linux offline, escaped titles)\n  ai-daemon lab-append-message <dir> <chat> <message> <user|assistant> (Linux offline, UTF-8 stdin)\n  ai-daemon lab-list-chats <dir> [after-chat] (Linux offline)\n  ai-daemon lab-read-messages <dir> <chat> <after-seq> (Linux offline)\n  ai-daemon lab-delete-chat <dir> <chat> --confirm (Linux offline)\n  ai-daemon lab-create-session <dir> <session> <chat> (Linux offline)\n  ai-daemon lab-close-session <dir> <session> (Linux offline)\n  ai-daemon lab-list-sessions <dir> [after-session] (Linux offline)\n  ai-daemon lab-run-session <dir> <run> (Linux offline, read-only reference)\n  ai-daemon lab-create-workspace <dir> <workspace> (Linux offline)\n  ai-daemon lab-create-project <dir> <project> <workspace> (Linux offline)\n  ai-daemon lab-rename-project <dir> <project> (Linux offline, UTF-8 name stdin, no newline)\n  ai-daemon lab-canonical-metadata --help (Linux offline, canonical metadata only)\n  ai-daemon lab-canonical-storage --help (Linux offline, explicit canonical CAS)\n  ai-daemon lab-list-named-projects <dir> <workspace> [after-project] (Linux offline, escaped names)\n  ai-daemon lab-bind-project <dir> <chat> <project> (Linux offline)\n  ai-daemon lab-retire-workspace <dir> <workspace> --confirm (Linux offline)\n  ai-daemon lab-retire-project <dir> <project> --confirm (Linux offline)\n  ai-daemon lab-list-workspaces <dir> [after-workspace] (Linux offline)\n  ai-daemon lab-list-projects <dir> <workspace> [after-project] (Linux offline)\n  ai-daemon lab-chat-project <dir> <chat> (Linux offline)\n  ai-daemon lab-session-project <dir> <session> (Linux offline)\n  ai-daemon lab-set-preference <dir> <global|workspace|project|session> <id> <theme|language> <value> (Linux offline)\n  ai-daemon lab-set-rpc-profile <dir> <name> (Linux offline, bounded JSON stdin)\n  ai-daemon lab-get-rpc-profile <dir> <name> (Linux offline)\n  ai-daemon lab-preview-rpc-profile <dir> <name> (Linux offline, fixture JSON stdin)\n  ai-daemon lab-list-rpc-profiles <dir> (Linux offline)\n  ai-daemon lab-clear-rpc-profile <dir> <name> --confirm (Linux offline)\n  ai-daemon lab-rpc-status <dir> <incarnation> <job> (Linux offline, read-only)\n  ai-daemon lab-rpc-recovery-queue <dir> (Linux offline, read-only)\n  ai-daemon lab-rpc-schedule-history <dir> (Linux offline, read-only)\n  ai-daemon lab-rpc-quarantine <dir> <incarnation> <job> --confirm (Linux offline, no physical dispatch)\n  ai-daemon lab-rpc-reservation-intent <dir> <incarnation> <job> (Linux offline, read-only)\n  ai-daemon lab-clear-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon lab-resolve-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon upgrade <private-data-directory>\n  ai-daemon policy <private-data-directory>\n  ai-daemon set-autostart <private-data-directory> <on|off>\n  ai-daemon replay <private-data-directory> <owner> <run> <client> <limit>\n  ai-daemon ack <private-data-directory> <owner> <run> <client> <sequence>\n  ai-daemon check <private-data-directory>\n  ai-daemon lab-storage-diagnose <private-data-directory> [private-backup-directory] (Linux, observation only)\n  ai-daemon queue-check-job <private-data-directory> <job>\n  ai-daemon lab-schedule-check-job <dir> <job> <not-before-utc-ms> <expires-utc-ms>\n  ai-daemon lab-expire-check-windows <dir> (up to 128)\n  ai-daemon run-check-job <private-data-directory> <job>\n  ai-daemon check-job-status <private-data-directory> <job>\n  ai-daemon cancel-check-job <private-data-directory> <job>\n  ai-daemon recover-check-jobs <private-data-directory>\n  ai-daemon lab-check-job-history <private-data-directory> <job> (offline)\n  ai-daemon lab-check-cancel-reason <private-data-directory> <job> (offline, read-only)\n  ai-daemon lab-check-job-summary <private-data-directory> (offline)\n  ai-daemon lab-list-check-jobs <private-data-directory> [after-job] (offline, 16 per page)\n  ai-daemon lab-backup-preflight <private-data-directory> (offline, SQLite counts only)\n  ai-daemon lab-backup-rotation-preview (bounded fixture JSON stdin; no deletion)\n  ai-daemon lab-backup <private-data-directory> <new-backup-file>\n  ai-daemon lab-restore <trusted-backup-file> <empty-private-data-directory>\n  ai-daemon lab-audit-restore <current-authority-dir> <isolated-candidate-dir> (Linux offline, metadata only)\n  ai-daemon lab-check-queue <dir> (read-only UTC snapshot)\n  ai-daemon lab-list-pending-check-jobs <dir> [after-job] (offline, 16 per page)\n  ai-daemon lab-list-check-windows <dir> [after-job]\n  ai-daemon lab-check-details <dir> <all|pending|scheduled> [after-job]\n  ai-daemon lab-queue-check-batch <dir> <job>... (1-16 IDs)\n  ai-daemon lab-schedule-check-batch <dir> <start-utc-ms> <end-utc-ms> <job>...\n  ai-daemon lab-cancel-check-batch <dir> --confirm <job>...\n  ai-daemon subagents --help (Linux offline; configure profiles for an existing chat)\n  ai-daemon f15-remote-serve | f15-remote-run (Linux; one-shot operator-pinned SSH)\n  ai-daemon lab-agent-catalog --help (Linux offline; profiles and delegation metadata)\n\nDirectories must already exist and be private. Maintenance is offline only. Autostart is a stored preference, not OS activation. Backup/restore are unencrypted LAB operations for non-sensitive fixtures only.\n";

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
fn parse_job_batch(raw: &[OsString]) -> Result<Vec<JobId>, StoreError> {
    if !(1..=CHECK_BATCH_LIMIT).contains(&raw.len()) {
        return Err(StoreError::InvalidJobBatch);
    }
    raw.iter().map(parse_id).collect()
}
fn print_queue(queue: &CheckQueueSnapshot) {
    println!(
        "observed_ms={} queued={} running={} unscheduled={} due={} future={} expired={} dispatch_pending={} next_window_ms={}",
        queue.observed_ms,
        queue.queued,
        queue.running,
        queue.unscheduled,
        queue.due,
        queue.future,
        queue.expired,
        queue.dispatch_pending(),
        queue
            .next_window_ms
            .map_or_else(|| "none".to_owned(), |v| v.to_string())
    );
    if let Some(id) = &queue.next_job {
        println!("candidate_job={}", id.as_str());
    } else {
        println!("candidate_absent=true");
    }
}
async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    #[cfg(all(target_os = "linux", feature = "linux-product-credentials"))]
    if ai_daemon::product_credentials::run_cli(args).await? {
        return Ok(true);
    }
    #[cfg(all(windows, feature = "browser-session-lab"))]
    if args.first().is_some_and(|cmd| cmd == "lab-browser-owned") {
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() {
            return Err(std::io::Error::other("owned browser requires redirected pipes").into());
        }
        let confirmation = match args {
            [_] => None,
            [_, exe, hash] => Some(
                ai_context_engine::native_browser_confirmation::NativeConfirmation::new(exe, hash)?,
            ),
            _ => return Ok(false),
        };
        ai_daemon::browser_owned::run_with_confirmation(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            confirmation,
        )?;
        return Ok(true);
    }
    #[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
    if browser_serve::run(args).await? {
        return Ok(true);
    }
    #[cfg(all(target_os = "linux", feature = "claude-profile-lab"))]
    if claude_profiles::run(args).await? {
        return Ok(true);
    }
    #[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
    if codex_runtime_cli::run(args).await? {
        return Ok(true);
    }
    #[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
    if claude_read::run(args).await? {
        return Ok(true);
    }
    #[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
    if let [cmd, dir, confirm] = args {
        if cmd == "lab-claude-recover-socket" && confirm == "--confirm" {
            let removed = ai_daemon::claude_service::remove_stale_socket(Path::new(dir))
                .await
                .map_err(|e| {
                    std::io::Error::other(format!("Claude socket recovery refused: {e:?}"))
                })?;
            println!("claude_socket_removed={removed}");
            return Ok(true);
        }
    }
    #[cfg(all(target_os = "linux", feature = "linux-scheduler-project-view"))]
    if scheduler_project_view::run(args).await? {
        return Ok(true);
    }
    #[cfg(any(
        all(windows, feature = "windows-cas-backup-lab"),
        all(target_os = "linux", feature = "linux-cas-backup-lab")
    ))]
    if cas_backup::run(args).await? {
        return Ok(true);
    }
    #[cfg(feature = "scheduler-local-service-lab")]
    if scheduler_lab::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if agent_catalog::run(args)? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if args.len() == 1 && args[0] == ai_daemon::delegation_worker::WORKER {
        ai_daemon::delegation_worker::worker(std::io::stdin().lock(), std::io::stdout().lock())?;
        return Ok(true);
    }

    #[cfg(target_os = "linux")]
    if history::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if history_ipc::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if sessions::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if remote_subagent::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if subagents::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if catalog::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if canonical_storage::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if canonical_metadata::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if preferences::run(args).await? {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if rpc_profiles::run(args).await? {
        return Ok(true);
    }
    match args {
        [] => print!("{HELP}"),
        [cmd] if cmd == "--help" => {
            print!("{HELP}");
            #[cfg(all(target_os = "linux", feature = "linux-product-credentials"))]
            print!("{}", ai_daemon::product_credentials::CLI_HELP);
            #[cfg(all(target_os = "linux", feature = "claude-profile-lab"))]
            print!("{}", claude_profiles::HELP);
            #[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
            println!("  ai-daemon lab-claude-recover-socket <dir> --confirm (offline only)");
            #[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
            print!("{}", claude_read::HELP);
            #[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
            print!("{}", codex_runtime_cli::HELP);
        }
        [cmd] if cmd == "--version" => println!("ai-daemon {}", env!("CARGO_PKG_VERSION")),
        [cmd, dir] if cmd == "init" => {
            let db = Instance::initialize(Path::new(dir)).await?;
            db.close().await;
            println!("initialized");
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
            let mut clock = maintenance_clock::ClockGuard::new();
            clock.sample()?;
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = db
                .expire_check_queue_guarded(|utc| clock.observe(utc))
                .await;
            db.close().await;
            let report = result?;
            println!(
                "expired_cancelled={} expired_remaining={}",
                report.changed,
                report.snapshot.expired != 0
            );
            print_queue(&report.snapshot);
        }
        [cmd, dir] if cmd == "lab-check-queue" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.check_queue_snapshot(now_ms()?).await;
            db.close().await;
            print_queue(&result?);
        }
        [cmd, dir, rest @ ..] if cmd == "lab-queue-check-batch" => {
            let ids = parse_job_batch(rest)?;
            let jobs: Vec<_> = ids
                .into_iter()
                .map(|id| CheckAdmission { id, window: None })
                .collect();
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.admit_check_jobs(&jobs, now_ms()?).await;
            db.close().await;
            result?;
            println!("queued_count={}; no dispatch", jobs.len());
        }
        [cmd, dir, start, end, rest @ ..] if cmd == "lab-schedule-check-batch" => {
            let ids = parse_job_batch(rest)?;
            let window = CheckWindow {
                not_before_ms: parse_number(start)?,
                expires_ms: parse_number(end)?,
            };
            let jobs: Vec<_> = ids
                .into_iter()
                .map(|id| CheckAdmission {
                    id,
                    window: Some(window),
                })
                .collect();
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.admit_check_jobs(&jobs, now_ms()?).await;
            db.close().await;
            result?;
            println!("queued_count={} scheduled=true; no dispatch", jobs.len());
        }
        [cmd, dir, confirm, rest @ ..]
            if cmd == "lab-cancel-check-batch" && confirm == "--confirm" =>
        {
            let ids = parse_job_batch(rest)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.cancel_check_jobs(&ids, now_ms()?).await;
            db.close().await;
            result?;
            println!("cancelled_count={}", ids.len());
        }
        [cmd, dir, job] if cmd == "run-check-job" => {
            let id: JobId = parse_id(job)?;
            let state = supervisor::run_single_check(Path::new(dir), &id).await?;
            println!("state={}", state.as_str());
            if state != CheckJobState::Passed {
                return Err(StoreError::JobCheckFailed.into());
            }
        }
        [cmd, dir, job]
            if cmd == "queue-check-job"
                || cmd == "check-job-status"
                || cmd == "cancel-check-job" =>
        {
            let id: JobId = parse_id(job)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if cmd == "queue-check-job" {
                    db.queue_check_job(&id, now_ms()?).await?;
                    println!("state=queued");
                } else if cmd == "cancel-check-job" {
                    db.cancel_check_job(&id, now_ms()?).await?;
                    println!("state=cancelled");
                } else {
                    let detail = db
                        .check_job_detail(&id)
                        .await?
                        .ok_or(StoreError::JobTransition)?;
                    let status = detail.job;
                    println!(
                        "state={} created_ms={} updated_ms={} started_ms={}",
                        status.state.as_str(),
                        status.created_ms,
                        status.updated_ms,
                        status
                            .started_ms
                            .map_or_else(|| "none".to_owned(), |v| v.to_string())
                    );
                    if let Some(window) = detail.window {
                        let eligibility = detail.eligibility(now_ms()?);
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
        [cmd, dir, job] if cmd == "lab-check-cancel-reason" => {
            let id: JobId = parse_id(job)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.check_cancel_reason(&id).await;
            db.close().await;
            println!(
                "job={} cancel_reason={}",
                id.as_str(),
                result?.map_or("none", |r| r.as_str())
            );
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
        [cmd, dir, ..]
            if (cmd == "lab-list-check-jobs" || cmd == "lab-list-pending-check-jobs")
                && args.len() <= 3 =>
        {
            let after: Option<JobId> = args.get(2).map(parse_id).transpose()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = if cmd == "lab-list-pending-check-jobs" {
                db.list_pending_check_jobs(after.as_ref(), 16).await
            } else {
                db.list_check_jobs(after.as_ref(), 16).await
            };
            db.close().await;
            let page = result?;
            for record in page.records {
                println!(
                    "job={} state={} created_ms={} updated_ms={} started_ms={}",
                    record.id.as_str(),
                    record.job.state.as_str(),
                    record.job.created_ms,
                    record.job.updated_ms,
                    record
                        .job
                        .started_ms
                        .map_or_else(|| "none".to_owned(), |v| v.to_string())
                );
            }
            // Prefix distinguishes an empty next cursor from a valid ID such as 'none'.
            if let Some(next) = page.next {
                println!("next_job={}", next.as_str());
            } else {
                println!("end_of_page=true");
            }
        }
        [cmd, dir, ..] if cmd == "lab-list-check-windows" && args.len() <= 3 => {
            let after: Option<JobId> = args.get(2).map(parse_id).transpose()?;
            let db = Instance::open(Path::new(dir)).await?;
            let at = now_ms()?;
            let result = db.list_scheduled_checks(after.as_ref(), 16).await;
            db.close().await;
            let page = result?;
            println!("observed_ms={at}");
            for record in page.records {
                let eligibility = if record.job.state == CheckJobState::Queued {
                    record.window.eligibility(at)
                } else {
                    "terminal_or_running"
                };
                println!(
                    "job={} state={} not_before_ms={} expires_ms={} window={}",
                    record.id.as_str(),
                    record.job.state.as_str(),
                    record.window.not_before_ms,
                    record.window.expires_ms,
                    eligibility
                );
            }
            if let Some(id) = page.next {
                println!("next_job={}", id.as_str());
            } else {
                println!("end_of_page=true");
            }
        }
        [cmd, dir, mode, ..] if cmd == "lab-check-details" && args.len() <= 4 => {
            let mode = match mode.to_str() {
                Some("all") => CheckInventory::All,
                Some("pending") => CheckInventory::Pending,
                Some("scheduled") => CheckInventory::Scheduled,
                _ => return Err(StoreError::InvalidJobPage.into()),
            };
            let after: Option<JobId> = args.get(3).map(parse_id).transpose()?;
            let db = Instance::open(Path::new(dir)).await?;
            let at = now_ms()?;
            let result = db.list_check_details(mode, after.as_ref(), 16).await;
            db.close().await;
            let page = result?;
            println!("observed_ms={at}");
            for record in page.records {
                println!(
                    "job={} state={} created_ms={} updated_ms={} window={}",
                    record.id.as_str(),
                    record.job.state.as_str(),
                    record.job.created_ms,
                    record.job.updated_ms,
                    record.eligibility(at)
                );
                if let Some(window) = record.window {
                    println!(
                        "not_before_ms={} expires_ms={}",
                        window.not_before_ms, window.expires_ms
                    );
                }
            }
            if let Some(id) = page.next {
                println!("next_job={}", id.as_str());
            } else {
                println!("end_of_page=true");
            }
        }
        [cmd, dir] if cmd == "recover-check-jobs" => {
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = db.recover_check_queue(now_ms()?).await;
            db.close().await;
            let report = result?;
            println!("unknown_maintenance_jobs={}", report.changed);
            print_queue(&report.snapshot);
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "serve-ipc" => diagnostic::serve(Path::new(dir)).await?,
        #[cfg(target_os = "linux")]
        [cmd, dir, kind, id, confirm]
            if cmd == "lab-serve-preferences" && confirm == "--confirm-scope" =>
        {
            preferences_ipc::serve(Path::new(dir), kind, id).await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, chat, kind, id, mode]
            if cmd == "lab-serve-workbench"
                && (mode == "--confirm-scopes" || mode == "--confirm-scopes-chat-admin") =>
        {
            workbench_ipc::serve(
                Path::new(dir),
                ai_ipc::history::parse_chat_grants(
                    chat.to_str().ok_or(StoreError::InvalidHistory)?,
                )?,
                mode == "--confirm-scopes-chat-admin",
                preferences::scope(kind, id)?,
            )
            .await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, chat, confirm]
            if cmd == "lab-serve-history" && confirm == "--confirm-local-owner" =>
        {
            history_ipc::serve(Path::new(dir), parse_id(chat)?, false).await?
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, chat, confirm]
            if cmd == "lab-serve-history" && confirm == "--confirm-chat-admin" =>
        {
            history_ipc::serve(Path::new(dir), parse_id(chat)?, true).await?
        }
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
            let mut startup = maintenance_clock::StartupRecovery::begin();
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if signals.stop_pending().await {
                    return Ok(());
                }
                let report = startup.recover(&mut db).await?;
                #[cfg(all(target_os = "linux", feature = "f24-experiments"))]
                f24_startup::recover(&mut db).await;
                if signals.stop_pending().await {
                    return Ok(());
                }
                startup.admit(&db).await?;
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
            let result = db.backup(Path::new(file)).await;
            db.close().await;
            result?;
            println!("unencrypted LAB snapshot created");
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
