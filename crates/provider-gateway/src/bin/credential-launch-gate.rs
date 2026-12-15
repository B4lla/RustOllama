//! Trusted platform launch helper. No diagnostic output or fallback execution.
fn main() {
    #[cfg(target_os = "linux")]
    {
        let _ = ai_provider_gateway::credential_broker::local_process::linux_tree::gate_main();
    }
    #[cfg(all(windows, feature = "windows-process-tree"))]
    if let Ok(code) = ai_provider_gateway::credential_broker::local_process::windows_tree::gate_main() {
        std::process::exit(code);
    }
    // A successful Linux exec replaces this process; remaining returns fail.
    std::process::exit(125);
}
