//! Foreground daemon and opt-in Linux diagnostic IPC. Offline maintenance
//! commands require the same exclusive directory lease as serve.
#[cfg(target_os = "linux")]
mod diagnostic;
#[cfg(target_os = "linux")]
mod operational_log;
#[cfg(target_os = "linux")]
mod storage_diagnostic;
#[cfg(target_os = "linux")]
mod history;
#[cfg(target_os = "linux")]
mod sessions;
#[cfg(target_os = "linux")]
mod catalog;
#[cfg(target_os = "linux")]
mod preferences;
#[cfg(all(target_os = "linux",feature = "marketplace-sync-lab"))]
mod marketplace_operator;
mod supervisor;
mod stop_signals;
use ai_domain::{product, ClientId, JobId, OwnerId, RunId};
use ai_persistence::{CheckJobState, CheckWindow, Instance, StoreError, restore_new};
use std::{env, ffi::OsString, path::Path, process::ExitCode, time::{SystemTime, UNIX_EPOCH}};

const HELP: &str = "ai-daemon (F01 foundation; Linux diagnostic IPC opt-in)\n\nUSAGE:\n  ai-daemon init <private-data-directory>\n  ai-daemon serve <private-data-directory>\n  ai-daemon lab-supervise-maintenance <private-data-directory> (explicit fixed-job batch)\n  ai-daemon lab-supervise-scheduled-maintenance <private-data-directory> (fixed batch, one bounded future-window wait)\n  ai-daemon status <private-data-directory>\n  ai-daemon serve-ipc <private-data-directory> (Linux lab)\n  ai-daemon lab-recover-ipc-socket <private-data-directory> --confirm (Linux offline)\n  ai-daemon ipc-ping <private-data-directory> (Linux lab)\n  ai-daemon ipc-status <private-data-directory> (Linux lab)\n  ai-daemon bind-local-owner <private-data-directory> <owner> (Linux offline, explicit)\n  ai-daemon ipc-owner-summary <private-data-directory> (Linux read-only)\n  ai-daemon grant-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon revoke-replay <private-data-directory> <run> <client> (Linux offline)\n  ai-daemon ack-local-replay <private-data-directory> <run> <client> <sequence> (Linux offline)\n  ai-daemon ipc-replay-next <private-data-directory> <run> <client> (Linux read-only)\n  ai-daemon lab-create-chat <dir> <chat> (Linux offline)\n  ai-daemon lab-append-message <dir> <chat> <message> <user|assistant> (Linux offline, UTF-8 stdin)\n  ai-daemon lab-list-chats <dir> [after-chat] (Linux offline)\n  ai-daemon lab-read-messages <dir> <chat> <after-seq> (Linux offline)\n  ai-daemon lab-delete-chat <dir> <chat> --confirm (Linux offline)\n  ai-daemon lab-create-session <dir> <session> <chat> (Linux offline)\n  ai-daemon lab-close-session <dir> <session> (Linux offline)\n  ai-daemon lab-list-sessions <dir> [after-session] (Linux offline)\n  ai-daemon lab-run-session <dir> <run> (Linux offline, read-only reference)\n  ai-daemon lab-create-workspace <dir> <workspace> (Linux offline)\n  ai-daemon lab-create-project <dir> <project> <workspace> (Linux offline)\n  ai-daemon lab-bind-project <dir> <chat> <project> (Linux offline)\n  ai-daemon lab-retire-workspace <dir> <workspace> --confirm (Linux offline)\n  ai-daemon lab-retire-project <dir> <project> --confirm (Linux offline)\n  ai-daemon lab-list-workspaces <dir> [after-workspace] (Linux offline)\n  ai-daemon lab-list-projects <dir> <workspace> [after-project] (Linux offline)\n  ai-daemon lab-chat-project <dir> <chat> (Linux offline)\n  ai-daemon lab-session-project <dir> <session> (Linux offline)\n  ai-daemon lab-set-preference <dir> <global|workspace|project|session> <id> <theme|language> <value> (Linux offline)\n  ai-daemon lab-clear-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon lab-resolve-preference <dir> <scope-kind> <id> <key> (Linux offline)\n  ai-daemon lab-show-effective-settings <dir> <scope-kind> <id> (Linux offline)\n  ai-daemon lab-show-safety-settings <dir>\n  ai-daemon lab-preview-safety-settings <dir> <revision> <ask-mask> <terminal-ms> <terminal-bytes> <browser-redirects> <wire-bytes> <decoded-bytes>\n  ai-daemon lab-apply-safety-settings <dir> <revision> <ask-mask> <terminal-ms> <terminal-bytes> <browser-redirects> <wire-bytes> <decoded-bytes> <fingerprint>\n  ai-daemon lab-show-default-model <dir> <scope-kind> <id>\n  ai-daemon lab-preview-default-model <dir> <scope-kind> <id> <revision> <inherit|library-sha manifest-sha>\n  ai-daemon lab-apply-default-model <dir> <scope-kind> <id> <revision> <inherit|library-sha manifest-sha> <fingerprint>\n  ai-daemon lab-preview-setting <dir> <scope-kind> <id> <field> <value>\n  ai-daemon lab-apply-setting <dir> <scope-kind> <id> <field> <value> <fingerprint>\n  ai-daemon lab-preview-execution-settings <dir> <scope-kind> <id> <cpu|cuda> <context> <output> <threads> <gpu-layers> <startup-ms> <generation-ms> <margin> <steps> <calls> <tokens> <deadline-ms> <repeats> <children> <jobs> <max-context> <max-output> <max-threads> <max-gpu-layers> <max-startup-ms> <max-generation-ms> <max-steps> <max-calls> <max-tokens> <max-deadline-ms> <max-repeats> <max-children> <max-jobs>\n  ai-daemon lab-show-maintenance-policy <dir> (Linux offline, read-only)\n  ai-daemon lab-preview-maintenance-settings <dir> <revision> <on|off> <on|off|unset>\n  ai-daemon lab-apply-maintenance-settings <dir> <revision> <on|off> <on|off|unset> <fingerprint>\n  ai-daemon lab-list-model-libraries <dir> (Linux offline, read-only)\n  ai-daemon lab-init-marketplace-cache <dir> <owner> <separate-private-cache-dir> --confirm\n  ai-daemon lab-import-model-catalog <dir> <owner> <cache-dir> <generation> <sha> <fetched-ms> <expires-ms> --confirm (JSON stdin)\n  ai-daemon lab-search-model-catalog <dir> <owner> <cache-dir> <query> [filters]\n  ai-daemon lab-search-library-catalog <dir> <owner> <cache-dir> <library-sha> <cas-root> <filesystem-uuid> <query> [filters]\n  filters: --architecture ID --quantization ID --license ID --max-bytes N --min-context N --vision --tools --favorites --tag ID --local-only (library only)\n  ai-daemon lab-mark-model-catalog <dir> <owner> <cache-dir> <catalog-gen> <catalog-sha> <marks-gen> <model> <version> <variant> <entry-sha> <on|off> <expires-ms> --confirm [tags...]\n  ai-daemon lab-import-connector-catalog <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <generation> <sha> <fetched-ms> <expires-ms> --confirm (JSON stdin)\n  ai-daemon lab-search-connector-catalog <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <query>\n  ai-daemon lab-hf-search <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <query>\n  ai-daemon lab-hf-revision <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <repo> <revision>\n  ai-daemon lab-ollama-manifest <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <namespace> <model> <tag>\n  ai-daemon lab-registry-search <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <latest|all> <query>\n  ai-daemon lab-hf-review <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <repo> <revision> <artifact> <publisher> <license> <architecture> <quantization> <provenance-sha> [--replace-expired]\n  ai-daemon lab-ollama-review <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <namespace> <model> <tag> <artifact> <publisher> <license> <architecture> <quantization> <provenance-sha> [--replace-expired]\n  ai-daemon lab-registry-review <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <query> <name> <version> <publisher> <license> <evidence-sha> [--replace-expired]\n  ai-daemon lab-custom-mcp-save <dir> <owner> <cache-dir> <workspace> <project|-> <conversation> <session> <id> <version> <https-endpoint>\n  ai-daemon lab-probe-library-binding <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> (Linux model-marketplace, observation only)\n  ai-daemon lab-inspect-model-library <dir> <owner> <library-sha> <cas-root> <filesystem-uuid>\n  ai-daemon lab-assess-model-library <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <reserve-bytes> <staging-bytes>\n  ai-daemon lab-verify-preferred-library <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <scope-kind> <id>\n  ai-daemon lab-preview-verified-default-library <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <scope-kind> <id> <revision> <manifest-sha>\n  ai-daemon lab-apply-verified-default-library <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <scope-kind> <id> <revision> <manifest-sha> <review-sha>\n  ai-daemon lab-preview-preferred-execution <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <scope-kind> <id> <cpu|cuda> <context> <output> <threads> <gpu-layers> <startup-ms> <generation-ms> <margin> <steps> <calls> <tokens> <deadline-ms> <repeats> <children> <jobs> <max-context> <max-output> <max-threads> <max-gpu-layers> <max-startup-ms> <max-generation-ms> <max-steps> <max-calls> <max-tokens> <max-deadline-ms> <max-repeats> <max-children> <max-jobs>\n  ai-daemon lab-list-library-downloads <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <max-jobs>\n  ai-daemon lab-preview-library-pause <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <max-jobs> <job-sha> <nonce-sha>\n  ai-daemon lab-apply-library-pause <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <max-jobs> <job-sha> <nonce-sha> <issued-ms> <library-revision> <review-sha>\n  ai-daemon lab-preview-library-recovery <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <max-jobs> <job-sha> <nonce-sha>\n  ai-daemon lab-apply-library-recovery <dir> <owner> <library-sha> <cas-root> <filesystem-uuid> <max-jobs> <job-sha> <nonce-sha> <issued-ms> <library-revision> <review-sha>\n  ai-daemon lab-export-settings <dir> <scope-kind> <id> (Linux offline, JSON stdout)\n  ai-daemon lab-preview-settings <dir> <scope-kind> <id> (Linux offline, JSON stdin)\n  ai-daemon lab-apply-settings <dir> <scope-kind> <id> <fingerprint> (same JSON stdin)\n  ai-daemon lab-preview-reset-settings <dir> <scope-kind> <id> <field>... (Linux offline)\n  ai-daemon lab-apply-reset-settings <dir> <scope-kind> <id> <fingerprint> <field>... (Linux offline)\n  ai-daemon lab-list-settings-profiles <dir> (Linux offline, schema required)\n  ai-daemon lab-show-settings-profile <dir> <profile-id>\n  ai-daemon lab-preview-save-settings-profile <dir> <profile-id> <revision> <name> (JSON stdin)\n  ai-daemon lab-save-settings-profile <dir> <profile-id> <revision> <name> <fingerprint> (same JSON stdin)\n  ai-daemon lab-preview-delete-settings-profile <dir> <profile-id> <revision>\n  ai-daemon lab-delete-settings-profile <dir> <profile-id> <revision> <fingerprint>\n  ai-daemon lab-preview-apply-settings-profile <dir> <profile-id> <revision> <scope-kind> <id>\n  ai-daemon lab-apply-settings-profile <dir> <profile-id> <revision> <scope-kind> <id> <fingerprint>\n  ai-daemon upgrade <private-data-directory>\n  ai-daemon policy <private-data-directory>\n  ai-daemon set-autostart <private-data-directory> <on|off>\n  ai-daemon replay <private-data-directory> <owner> <run> <client> <limit>\n  ai-daemon ack <private-data-directory> <owner> <run> <client> <sequence>\n  ai-daemon check <private-data-directory>\n  ai-daemon lab-storage-diagnose <private-data-directory> [private-backup-directory] (Linux, observation only)\n  ai-daemon queue-check-job <private-data-directory> <job>\n  ai-daemon lab-schedule-check-job <dir> <job> <not-before-utc-ms> <expires-utc-ms>\n  ai-daemon lab-expire-check-windows <dir> (up to 128)\n  ai-daemon run-check-job <private-data-directory> <job>\n  ai-daemon check-job-status <private-data-directory> <job>\n  ai-daemon cancel-check-job <private-data-directory> <job>\n  ai-daemon recover-check-jobs <private-data-directory>\n  ai-daemon lab-check-job-history <private-data-directory> <job> (offline)\n  ai-daemon lab-check-job-summary <private-data-directory> (offline)\n  ai-daemon lab-list-check-jobs <private-data-directory> [after-job] (offline, 16 per page)\n  ai-daemon lab-backup-preflight <private-data-directory> (offline, SQLite counts only)\n  ai-daemon lab-backup-rotation-preview (bounded fixture JSON stdin; no deletion)\n  ai-daemon lab-backup <private-data-directory> <new-backup-file>\n  ai-daemon lab-restore <trusted-backup-file> <empty-private-data-directory>\n  ai-daemon lab-audit-restore <current-authority-dir> <isolated-candidate-dir> (Linux offline, metadata only)\n\nDirectories must already exist and be private. Maintenance is offline only. Autostart is a stored preference, not OS activation. Backup/restore are unencrypted LAB operations for non-sensitive fixtures only.\n";

fn now_ms() -> Result<u64, StoreError> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| StoreError::IntegerRange)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| StoreError::IntegerRange)
}
fn parse_id<K>(raw: &OsString) -> Result<ai_domain::Id<K>, StoreError> {
    ai_domain::Id::parse(raw.to_str().ok_or(StoreError::InvalidEvent)?)
        .map_err(|_| StoreError::InvalidEvent)
}
fn parse_number<T: std::str::FromStr>(raw: &OsString) -> Result<T, StoreError> {
    raw.to_str().ok_or(StoreError::IntegerRange)?.parse().map_err(|_| StoreError::IntegerRange)
}
async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if history::run(args).await? { return Ok(true); }
    #[cfg(target_os = "linux")]
    if sessions::run(args).await? { return Ok(true); }
    #[cfg(target_os = "linux")]
    if catalog::run(args).await? { return Ok(true); }
    #[cfg(target_os = "linux")]
    if preferences::run(args).await? { return Ok(true); }
    match args {
        [] => print!("{HELP}"),
        [cmd] if cmd == "--help" => print!("{HELP}"),
        [cmd] if cmd == "--version" => println!("ai-daemon {}", env!("CARGO_PKG_VERSION")),
        [cmd, dir] if cmd == "init" => {
            let db = Instance::initialize(Path::new(dir)).await?;
            db.close().await;
            println!("initialized");
        }
        [cmd, dir] if cmd == "upgrade" => {
            Instance::upgrade(Path::new(dir)).await?;
            println!("schema upgraded to 12");
        }
        [cmd, dir] if cmd == "policy" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result=async{
                if db.owner_maintenance_schema_present().await?{
                    #[cfg(target_os="linux")]
                    {
                        let uid=ai_ipc::linux::local_uid()?;
                        let status=db.maintenance_settings_status(uid).await.map_err(|_|std::io::Error::other("owner maintenance settings unavailable"))?;
                        return Ok::<_,Box<dyn std::error::Error>>((status.owner.preferences.autostart,"owner",status.migration_pending()));
                    }
                    #[cfg(not(target_os="linux"))]
                    return Err(std::io::Error::other("owner maintenance settings require platform authentication").into());
                }
                let prefs=db.product_preferences().await?;
                Ok((prefs.autostart_requested,"legacy",false))
            }.await;
            db.close().await;
            let (autostart_requested,autostart_source,migration_pending)=result?;
            println!("name={} distribution={} license={}", product::NAME, product::DISTRIBUTION, product::LICENSE);
            println!("codex={} claude={} local_git_default={}", product::CODEX_MODE, product::CLAUDE_MODE, product::LOCAL_GIT_DEFAULT);
            println!("api_budget_eur={} billable_api={} paid_fallback={} auto_push={}", product::ADDITIONAL_API_BUDGET_EUR, product::BILLABLE_API_ENABLED, product::AUTO_PAID_FALLBACK, product::AUTO_PUSH);
            println!("connectors={} external_write_confirmation={} history={}", product::CONNECTOR_POLICY, product::EXTERNAL_WRITE_CONFIRMATION, product::HISTORY_RETENTION);
            println!("backups_required={} target={} encryption_required={} exclude_secrets={} implementation=unavailable", product::BACKUPS_ENABLED_REQUIRED, product::BACKUP_TARGET, product::BACKUP_ENCRYPTION_REQUIRED, product::BACKUP_EXCLUDE_SECRETS);
            println!("autostart_configurable={} autostart_requested={} autostart_source={} migration_pending={} autostart_activation=unavailable continue_tasks_required={}", product::AUTOSTART_CONFIGURABLE, autostart_requested,autostart_source,migration_pending, product::CONTINUE_ACTIVE_TASKS_ON_UI_CLOSE);
        }
        [cmd, dir, value] if cmd == "set-autostart" => {
            let requested = match value.to_str() { Some("on") => true, Some("off") => false, _ => return Ok(false) };
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.set_autostart_preference(requested).await;
            db.close().await;
            result.map_err(|_| std::io::Error::other("legacy autostart write rejected; inspect owner maintenance settings and use lab-preview-maintenance-settings if available"))?;
            println!("legacy autostart preference saved; no OS service changed");
        }
        [cmd, dir, owner, run, client, number] if cmd == "replay" || cmd == "ack" => {
            let owner: OwnerId = parse_id(owner)?;
            let run: RunId = parse_id(run)?;
            let client: ClientId = parse_id(client)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if cmd == "ack" {
                    db.acknowledge(&owner, &run, &client, parse_number(number)?).await?;
                    println!("acknowledged");
                } else {
                    for record in db.replay_for(&owner, &run, &client, parse_number(number)?).await? {
                        println!("sequence={} timestamp_ms={} state={:?}", record.event.sequence(), record.event.timestamp_ms(), record.event.state());
                    }
                }
                Ok::<(), StoreError>(())
            }.await;
            db.close().await;
            result?;
        }
        [cmd, dir] if cmd == "status" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.status().await;
            db.close().await;
            let status = result?;
            println!("schema={} wal={} runs={} interrupted={}", status.schema_version, status.wal_enabled, status.run_count, status.interrupted_count);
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
            let window = CheckWindow { not_before_ms: parse_number(start)?, expires_ms: parse_number(end)? };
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
            }.await;
            db.close().await;
            let (count, remaining) = result?;
            println!("expired_cancelled={count} expired_remaining={remaining}");
        }
        [cmd, dir, job] if cmd == "queue-check-job" || cmd == "run-check-job"
            || cmd == "check-job-status" || cmd == "cancel-check-job" => {
            let id: JobId = parse_id(job)?;
            let mut db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if cmd == "queue-check-job" {
                    db.queue_check_job(&id, now_ms()?).await?;
                    println!("state=queued");
                } else if cmd == "run-check-job" {
                    let state = db.run_check_job(&id).await?;
                    println!("state={}", state.as_str());
                    if state != CheckJobState::Passed { return Err(StoreError::JobCheckFailed); }
                } else if cmd == "cancel-check-job" {
                    db.cancel_check_job(&id, now_ms()?).await?;
                    println!("state=cancelled");
                } else {
                    let status = db.check_job_status(&id).await?.ok_or(StoreError::JobTransition)?;
                    println!("state={} created_ms={} updated_ms={} started_ms={}", status.state.as_str(), status.created_ms,
                        status.updated_ms, status.started_ms.map_or_else(|| "none".to_owned(), |v| v.to_string()));
                    if let Some(window) = db.check_job_window(&id).await? {
                        let eligibility = if status.state == CheckJobState::Queued { window.eligibility(now_ms()?) } else { "terminal_or_running" };
                        println!("not_before_ms={} expires_ms={} window={eligibility}", window.not_before_ms, window.expires_ms);
                    }
                }
                Ok::<(), StoreError>(())
            }.await;
            db.close().await;
            result?;
        }
        [cmd, dir, job] if cmd == "lab-check-job-history" => {
            let id: JobId = parse_id(job)?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.check_job_history(&id).await;
            db.close().await;
            for event in result?.ok_or(StoreError::JobTransition)? {
                println!("seq={} source={} state={} recorded_ms={} started_ms={}", event.seq,
                    event.source.as_str(), event.state.as_str(), event.recorded_ms,
                    event.started_ms.map_or_else(|| "none".to_owned(), |v| v.to_string()));
            }
        }
        [cmd, dir] if cmd == "lab-check-job-summary" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.summarize_check_jobs().await;
            db.close().await;
            let summary = result?;
            println!("queued={} running={} passed={} failed={} cancelled={} unknown={}",
                summary.queued, summary.running, summary.passed, summary.failed, summary.cancelled, summary.unknown);
        }
        [cmd, dir, ..] if cmd == "lab-list-check-jobs" && args.len() <= 3 => {
            let after: Option<JobId> = args.get(2).map(parse_id).transpose()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.list_check_jobs(after.as_ref(), 16).await;
            db.close().await;
            let page = result?;
            for record in page.records {
                println!("job={} state={} created_ms={} updated_ms={} started_ms={}", record.id.as_str(), record.job.state.as_str(),
                    record.job.created_ms, record.job.updated_ms, record.job.started_ms.map_or_else(|| "none".to_owned(), |v| v.to_string()));
            }
            // Prefix distinguishes an empty next cursor from a valid ID such as 'none'.
            if let Some(next) = page.next { println!("next_job={}", next.as_str()); }
            else { println!("end_of_page=true"); }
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
        [cmd, dir] if cmd == "ipc-ping" => diagnostic::client(Path::new(dir), ai_ipc::control::Operation::Ping).await?,
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "ipc-status" => diagnostic::client(Path::new(dir), ai_ipc::control::Operation::Status).await?,
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "ipc-owner-summary" => diagnostic::client(Path::new(dir), ai_ipc::control::Operation::OwnerSummary).await?,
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
            let result = if cmd == "grant-replay" { db.grant_replay(uid, &run, &client).await }
                else { db.revoke_replay(uid, &run, &client).await };
            db.close().await;
            result?;
            println!("local replay policy updated; client label is not a credential");
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, run, client] if cmd == "ipc-replay-next" => {
            diagnostic::replay(Path::new(dir), &parse_id::<ai_domain::Run>(run)?, &parse_id::<ai_domain::Client>(client)?).await?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, run, client, sequence] if cmd == "ack-local-replay" => {
            let run: RunId = parse_id(run)?;
            let client: ClientId = parse_id(client)?;
            let sequence = parse_number(sequence)?;
            let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
            let uid = ai_ipc::linux::local_uid()?;
            let db = Instance::open(&dir).await?;
            let result = db.acknowledge_local_replay(uid, &run, &client, sequence).await;
            db.close().await;
            result?;
            println!("local replay acknowledged");
        }
        #[cfg(not(target_os = "linux"))]
        [cmd, _] if cmd == "serve-ipc" || cmd == "ipc-ping" || cmd == "ipc-status" || cmd == "ipc-owner-summary" => {
            eprintln!("Diagnostic IPC unavailable on this platform; no fallback.");
            return Ok(false);
        }
        [cmd, dir] if cmd == "lab-supervise-maintenance" || cmd == "lab-supervise-scheduled-maintenance" =>
            supervisor::supervise(Path::new(dir), cmd == "lab-supervise-scheduled-maintenance").await?,
        [cmd, dir] if cmd == "lab-maintenance-worker" => supervisor::worker(Path::new(dir), false).await?,
        [cmd, dir, flag] if cmd == "lab-maintenance-worker" && flag == "--wait-window" => supervisor::worker(Path::new(dir), true).await?,
        [cmd, dir] if cmd == "serve" => {
            let mut signals = stop_signals::StopSignals::register()?;
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                if signals.stop_pending().await { return Ok(()); }
                let report = db.recover_interrupted(now_ms()?).await?;
                if signals.stop_pending().await { return Ok(()); }
                println!("ready (no IPC); recovered={} unknown_maintenance_jobs={}", report.interrupted, report.unknown_maintenance_jobs);
                signals.wait().await;
                Ok::<(), StoreError>(())
            }.await;
            db.close().await;
            result?;
            println!("stopped");
        }
        [cmd, dir] if cmd == "lab-backup-preflight" => {
            let report = Instance::backup_preflight(Path::new(dir)).await?;
            println!("schema={} sqlite_allocated_bytes={} cas=unknown fixture_blocked={} backup_authorized=false",
                report.sqlite_schema, report.sqlite_allocated_bytes, report.fixture_blocked);
            for table in report.tables { println!("table={} rows={}", table.table, table.rows); }
        }
        [cmd] if cmd == "lab-backup-rotation-preview" => {
            use std::io::Read;
            let mut input = Vec::new();
            std::io::stdin().lock().take((ai_persistence::MAX_ROTATION_BYTES + 1) as u64).read_to_end(&mut input)?;
            let report = ai_persistence::preview_lab_rotation(&input)?;
            println!("daily_covered={} weekly_covered={} coverage_complete={} deletion_authorized=false",
                report.daily_covered, report.weekly_covered, report.coverage_complete);
            for entry in report.entries {
                println!("id={} daily={} weekly={} protected={} claimed_verified={} review_candidate={}",
                    entry.id, entry.daily, entry.weekly, entry.protected, entry.claimed_verified, entry.review_candidate);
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
            if authority == candidate { return Err(StoreError::RestoreAuditUnavailable.into()); }
            let uid = ai_ipc::linux::local_uid()?;
            let mut current = Instance::open(&authority).await?;
            let mut staged = Instance::open(&candidate).await?;
            let result = async {
                if current.local_owner_summary(uid).await?.is_none() || staged.local_owner_summary(uid).await?.is_none() {
                    return Err(StoreError::RestoreAuditUnavailable);
                }
                current.audit_restore_candidate(&mut staged).await
            }.await;
            staged.close().await;
            current.close().await;
            let report = result?;
            println!("missing_terminal={} unexpected_terminal={} stale_preferences={} active_grants={} pending_jobs={} job_terminal_mismatches={} run_terminal_mismatches={} run_history_mismatches={} job_history_mismatches={} missing_preferences={} unfinished_runs={} autostart_requested={} metadata_clear={} restore_authorized=false",
                report.missing_terminal, report.unexpected_terminal, report.stale_preferences, report.active_grants,
                report.pending_jobs, report.job_terminal_mismatches, report.run_terminal_mismatches, report.run_history_mismatches, report.job_history_mismatches, report.missing_preferences, report.unfinished_runs, report.autostart_requested, report.metadata_clear());
            if !report.metadata_clear() { return Err(StoreError::RestoreAuditUnavailable.into()); }
        }
        [cmd, file, dir] if cmd == "lab-restore" => {
            restore_new(Path::new(file), Path::new(dir)).await?;
            println!("LAB snapshot restored to new database; pending work quarantined, replay revoked, autostart disabled if present");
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
        Ok(false) => { eprintln!("Invalid arguments. See ai-daemon --help."); ExitCode::from(2) }
        Err(error) => { eprintln!("ai-daemon: {error}"); ExitCode::FAILURE }
    }
}
