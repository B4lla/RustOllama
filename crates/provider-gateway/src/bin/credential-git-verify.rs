//! Offline Git object verification entrypoint; no diagnostic output.
fn main() {
    #[cfg(target_os = "linux")]
    if ai_provider_gateway::credential_broker::host::contained_git::staging::graph::helper_main().is_ok() {
        return;
    }
    std::process::exit(125);
}
