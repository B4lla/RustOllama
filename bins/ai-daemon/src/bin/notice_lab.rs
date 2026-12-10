//! Standalone F16 laboratory. Never started by the product daemon.
//! Explicit operator commands, no scheduler writes or IPC.
#[cfg(target_os = "linux")]
mod linux_notice_lab;
#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    linux_notice_lab::main().await
}
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("F16 notice laboratory is supported only on Linux");
    std::process::ExitCode::FAILURE
}
