//! Private Git credential protocol endpoint; errors are never printed.
fn main() {
    #[cfg(target_os = "linux")]
    if ai_provider_gateway::credential_broker::host::contained_git::staging::cleanup::https::helper_main().is_ok() {
        return;
    }
    std::process::exit(125);
}
