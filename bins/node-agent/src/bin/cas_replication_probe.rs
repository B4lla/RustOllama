//! Explicit opt-in local operator commands; default node-agent unchanged.
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    ai_node_agent::cas_replication::operator::main().await
}
