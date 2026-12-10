use ai_workspace::{Error, MAX_FILE, Workspace};
use serde::Serialize;
use std::{
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

const USAGE: &str = "Offline laboratory ONLY; use a private, quiescent copy without secrets.\n\
workspace-probe <absolute-root> <absolute-control-dir> list [relative-dir]\n\
workspace-probe <absolute-root> <absolute-control-dir> read <relative-file> <byte-offset> <byte-length>\n\
workspace-probe <absolute-root> <absolute-control-dir> search <relative-file> <literal> <max-matches>\n\
workspace-probe <absolute-root> <absolute-control-dir> replace <relative-file> <expected-sha256> < new.txt\n\
workspace-probe <absolute-root> <absolute-control-dir> rollback <checkpoint-sha256>\n\
Existing UTF-8 files only; one control directory per root; no hostile concurrent writers.\n\
Checkpoints contain plaintext source. No sandbox, agent or daemon integration.";

fn emit(value: &impl Serialize) -> Result<(), Box<dyn std::error::Error>> {
    serde_json::to_writer(io::stdout().lock(), value)?;
    println!();
    Ok(())
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    let (root, control, command) = match args.as_slice() {
        [root, control, command @ ..] if !command.is_empty() => (root, control, command),
        _ => return Err("invalid arguments; use --help".into()),
    };
    // Parse command shape before opening the control directory or creating a lock.
    let shape: Vec<&str> = command.iter().map(String::as_str).collect();
    match shape.as_slice() {
        ["list"]
        | ["list", _]
        | ["read", _, _, _]
        | ["search", _, _, _]
        | ["replace", _, _]
        | ["rollback", _] => {}
        _ => return Err("invalid command; use --help".into()),
    }
    let workspace = Workspace::open(Path::new(root), Path::new(control))?;
    match shape.as_slice() {
        ["list"] => emit(&workspace.list(None)?),
        ["list", dir] => emit(&workspace.list(Some(dir))?),
        ["read", file, offset, length] => {
            emit(&workspace.read(file, offset.parse()?, length.parse()?)?)
        }
        ["search", file, needle, limit] => emit(&workspace.search(file, needle, limit.parse()?)?),
        ["replace", file, expected] => {
            let mut input = Vec::new();
            io::stdin()
                .lock()
                .take(MAX_FILE as u64 + 1)
                .read_to_end(&mut input)?;
            if input.len() > MAX_FILE {
                return Err(Error::Limit.into());
            }
            emit(&workspace.replace(file, expected, &input)?)
        }
        ["rollback", checkpoint] => emit(&workspace.rollback(checkpoint)?),
        _ => Err("invalid command".into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("workspace-probe: {error}");
            ExitCode::FAILURE
        }
    }
}
