use ai_runtime_llamacpp::rpc_journal::{Error, inspect};
use std::{env, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(root) = args.next() else {
        eprintln!("Usage: rpc-journal-inspect <private-journal-directory>");
        return ExitCode::from(2);
    };
    if args.next().is_some() {
        eprintln!("Usage: rpc-journal-inspect <private-journal-directory>");
        return ExitCode::from(2);
    }
    match inspect(Path::new(&root)) {
        Ok((revision, view)) => {
            println!(
                "revision={revision} run_incarnation={} job={} phase={:?} end={:?} nodes={} clock_floor={}",
                view.id.incarnation,
                view.id.job,
                view.phase,
                view.end,
                view.nodes.len(),
                view.now,
            );
            for node in view.nodes {
                println!(
                    "node={} peer_epoch={} generation={} state={:?} reviewed_release={}",
                    node.participant.fence.node,
                    node.participant.fence.peer_epoch,
                    node.participant.fence.generation,
                    node.state,
                    node.absence.is_some(),
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            // Do not disclose paths, checkpoint bodies, grants or raw I/O errors.
            let reason = match error {
                Error::Missing => "journal not found",
                Error::Busy => "journal is owned by a running coordinator",
                Error::UnsafeDirectory => "journal directory or entry is unsafe",
                Error::UnsupportedPlatform => "journal support is not available on this platform",
                Error::Version => "unsupported journal version",
                Error::Corrupt => "journal failed integrity verification",
                Error::Limit => "journal limit exceeded",
                _ => "journal could not be inspected",
            };
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
