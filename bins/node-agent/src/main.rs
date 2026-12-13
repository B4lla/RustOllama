//! Explicit one-shot diagnostics and opt-in internal Linux runtime bootstrap.
//! No listeners or service installation.
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(all(target_os = "linux", feature = "rpc-transport-host", feature = "credential-receipt-journal"))]
    if args.first().and_then(|a| a.to_str()) == Some("__contained-runtime-bootstrap") {
        return match ai_node_agent::inference_stop::linux_launch::bootstrap(&args[1..]) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(_) => std::process::ExitCode::FAILURE,
        };
    }
    if args.len() != 1 {
        eprintln!("Usage: ai-node-agent inventory|resources");
        return std::process::ExitCode::from(2);
    }
    let json = match args[0].to_str() {
        Some("inventory") => {
            serde_json::to_string_pretty(&ai_node_agent::inventory::local_inventory())
        }
        Some("resources") => serde_json::to_string_pretty(&ai_node_agent::resources::observe()),
        _ => {
            eprintln!("Usage: ai-node-agent inventory|resources");
            return std::process::ExitCode::from(2);
        }
    };
    match json {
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
