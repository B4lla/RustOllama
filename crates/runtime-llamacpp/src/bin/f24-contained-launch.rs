//! Dedicated root-operated lab helper. Never install setuid or expose as IPC.
#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use ai_runtime_llamacpp::rpc_store::f24::linux_cgroup::launcher::helper_main;
    use std::{path::Path, process::ExitCode};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        eprintln!("f24-contained-launch: expected trusted cgroup root and attempt directory");
        return ExitCode::from(2);
    }
    match helper_main(Path::new(&args[0]), Path::new(&args[1])) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
