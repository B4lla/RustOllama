//! Foreground daemon foundation: no network or IPC listener. Offline maintenance
//! commands require the same exclusive directory lease as serve.
use ai_persistence::{Instance, StoreError, restore_new};
use std::{env, ffi::OsString, path::Path, process::ExitCode, time::{SystemTime, UNIX_EPOCH}};

const HELP: &str = "ai-daemon (F01 foundation, NO IPC)\n\nUSAGE:\n  ai-daemon init <private-data-directory>\n  ai-daemon serve <private-data-directory>\n  ai-daemon status <private-data-directory>\n  ai-daemon check <private-data-directory>\n  ai-daemon backup <private-data-directory> <new-backup-file>\n  ai-daemon restore <trusted-backup-file> <empty-private-data-directory>\n\nDirectories must already exist and be private. Maintenance is offline only.\n";

fn now_ms() -> Result<u64, StoreError> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| StoreError::IntegerRange)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| StoreError::IntegerRange)
}
async fn run(args: &[OsString]) -> Result<bool, StoreError> {
    match args {
        [] => print!("{HELP}"),
        [cmd] if cmd == "--help" => print!("{HELP}"),
        [cmd] if cmd == "--version" => println!("ai-daemon {}", env!("CARGO_PKG_VERSION")),
        [cmd, dir] if cmd == "init" => {
            let db = Instance::initialize(Path::new(dir)).await?;
            db.close().await;
            println!("initialized");
        }
        [cmd, dir] if cmd == "status" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.status().await;
            db.close().await;
            let status = result?;
            println!("schema={} wal={} runs={} interrupted={}", status.schema_version, status.wal_enabled, status.run_count, status.interrupted_count);
        }
        [cmd, dir] if cmd == "check" => {
            Instance::check(Path::new(dir)).await?;
            println!("database integrity check passed (offline)");
        }
        [cmd, dir] if cmd == "serve" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = async {
                let report = db.recover_interrupted(now_ms()?).await?;
                println!("ready (no IPC); recovered={}", report.interrupted);
                tokio::signal::ctrl_c().await?;
                Ok::<(), StoreError>(())
            }.await;
            db.close().await;
            result?;
            println!("stopped");
        }
        [cmd, dir, file] if cmd == "backup" => {
            let db = Instance::open(Path::new(dir)).await?;
            let result = db.backup(Path::new(file)).await;
            db.close().await;
            result?;
            println!("backup created");
        }
        [cmd, file, dir] if cmd == "restore" => {
            restore_new(Path::new(file), Path::new(dir)).await?;
            println!("restored to new database");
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
