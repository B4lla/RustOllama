mod browse;
mod download_cli;
mod upstream_cli;
mod acquire_cli;
mod relocation_cli;
mod compatibility_cli;
mod reclaim_cli;
use ai_model_store::{Limits, Store};
use std::{error::Error, path::Path, process::ExitCode};

const HELP: &str = "Offline laboratory (private existing directory; no runtime activation)\n\
model-store-probe import ROOT FILE MAX_IMPORT_BYTES MAX_COMMITTED_BYTES METADATA_BYTES [EXPECTED_SHA256|-] [SOURCE_LABEL|-]\n\
model-store-probe inspect ROOT MANIFEST_SHA256\n\
model-store-probe verify ROOT MANIFEST_SHA256\n\
model-store-probe list ROOT MAX_COUNT\n\
model-store-probe tag ROOT TAG MANIFEST_SHA256\n\
model-store-probe resolve ROOT TAG\n\
model-store-probe usage ROOT";

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args_os().skip(1)
        .map(|arg| arg.into_string().map_err(|_| "non-UTF-8 argument"))
        .collect::<Result<_, _>>()?;
    if args.is_empty() || (args.len() == 1 && args[0] == "--help") {
        println!("{HELP}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",browse::HELP,download_cli::HELP,upstream_cli::HELP,acquire_cli::HELP,relocation_cli::HELP,compatibility_cli::HELP,reclaim_cli::HELP);
        return Ok(());
    }
    if let Some(result)=browse::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=download_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=upstream_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=acquire_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=relocation_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=compatibility_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Some(result)=reclaim_cli::run(&args)? {
        println!("{}",serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    let command = args[0].as_str();
    // Validate shape and numeric arguments before opening/initializing a store.
    let limits = match (command, args.len()) {
        ("import", 6..=8) => Some(Limits { max_import_bytes: args[3].parse()?,
            max_committed_blob_bytes: args[4].parse()?, metadata_bytes: args[5].parse()? }),
        ("inspect" | "verify" | "list" | "resolve", 3) | ("tag", 4) | ("usage", 2) => None,
        _ => return Err(HELP.into()),
    };
    let count = if command == "list" { Some(args[2].parse::<usize>()?) } else { None };
    let store = Store::open(Path::new(&args[1]))?;
    let result = match command {
        "import" => {
            let expected = args.get(6).map(String::as_str).filter(|s| *s != "-");
            let source = args.get(7).map(String::as_str).filter(|s| *s != "-");
            let imported = store.import(Path::new(&args[2]), source, expected,
                limits.ok_or("missing limits")?, |_| true)?;
            serde_json::to_value(imported)?
        }
        "inspect" => serde_json::to_value(store.inspect(&args[2])?)?,
        "verify" => serde_json::json!({"hash_verified": true, "runtime_validated": false, "manifest": store.verify(&args[2])?}),
        "list" => serde_json::to_value(store.list(count.ok_or("missing count")?)?)?,
        "tag" => { store.tag(&args[2], &args[3])?; serde_json::json!({"created": true}) }
        "resolve" => serde_json::json!({"manifest_sha256": store.resolve_tag(&args[2])?}),
        "usage" => serde_json::json!({"committed_blob_bytes": store.committed_bytes()?}),
        _ => return Err(HELP.into()),
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("{e}"); ExitCode::FAILURE }
    }
}
