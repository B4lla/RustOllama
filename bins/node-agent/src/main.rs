//! Explicit one-shot diagnostic. Never listens, starts a runtime, or installs a service.
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != "inventory" {
        eprintln!("Usage: ai-node-agent inventory");
        return std::process::ExitCode::from(2);
    }
    match serde_json::to_string_pretty(&ai_node_agent::inventory::local_inventory()) {
        Ok(json) => {
            println!("{json}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Inventory serialization failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
