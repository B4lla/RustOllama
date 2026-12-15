//! Trusted Linux launch helper. No diagnostic output or fallback execution.
fn main() {
    #[cfg(target_os = "linux")]
    {
        let _ = ai_provider_gateway::credential_broker::local_process::linux_tree::gate_main();
    }
    // A successful exec replaces this process; all returns are failures.
    std::process::exit(125);
}
