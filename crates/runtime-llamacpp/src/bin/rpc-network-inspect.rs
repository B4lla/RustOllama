//! Explicit local diagnostic; never opens sockets or changes OS settings.
use ai_runtime_llamacpp::rpc_inventory::{MAX_CAPTURE_BYTES, linux_addresses, windows_addresses};
use std::{env, fs::File, io::Read, process::ExitCode};

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().ok_or("missing capture format")?;
    let path = args.next().ok_or("missing capture file")?;
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let mut raw = Vec::new();
    File::open(path)
        .map_err(|_| "cannot open capture")?
        .take(MAX_CAPTURE_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "cannot read capture")?;
    let inventory = match mode.to_str() {
        Some("--linux") => linux_addresses(&raw),
        Some("--windows") => windows_addresses(&raw),
        _ => return Err("expected --linux or --windows".into()),
    }
    .map_err(|error| format!("invalid capture: {error:?}"))?;
    let json = serde_json::to_string_pretty(&inventory).map_err(|_| "serialization failed")?;
    println!("{json}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
