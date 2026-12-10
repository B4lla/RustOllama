//! Offline capture inspection; never invokes Git or reads a repository.
use ai_git_inspect::{MAX_BYTES, parse_changes, parse_numstat, parse_status};
use std::{
    io::{self, Read},
    process::ExitCode,
};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mode = args.first().and_then(|a| a.to_str()).unwrap_or("");
    if args.is_empty() || (args.len() == 1 && mode == "--help") {
        println!(
            "ai-git-inspect <status|changes|numstat|index|hunks> --show-output\nRead a complete successful NUL-delimited Git capture, or a single-file hunk body for hunks, from stdin. Paths are displayed as raw bytes. Only for explicit local inspection; no Git execution."
        );
        return Ok(());
    }
    if args.len() != 2
        || args[1].to_str() != Some("--show-output")
        || !matches!(mode, "status" | "changes" | "numstat" | "index" | "hunks")
    {
        return Err("invalid arguments; use --help".into());
    }
    let mut raw = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > MAX_BYTES {
        return Err("capture exceeds laboratory limit".into());
    }
    // Debug formats byte paths as numeric arrays, never raw terminal escapes.
    match mode {
        "status" => println!("{:#?}", parse_status(&raw)?),
        "changes" => println!("{:#?}", parse_changes(&raw)?),
        "numstat" => println!("{:#?}", parse_numstat(&raw)?),
        "index" => println!("{:#?}", ai_git_inspect::review::parse_index(&raw)?),
        "hunks" => println!("{:#?}", ai_git_inspect::review::parse_hunks(&raw)?),
        _ => return Err("invalid mode".into()),
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Git capture rejected or input failed; check mode, framing and bounds");
            ExitCode::from(2)
        }
    }
}
