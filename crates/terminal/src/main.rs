//! Explicit operator-only CLI. No IPC, agent, shell, or persistent audit output.
use ai_domain::{OwnerId, WorkspaceId};
use ai_terminal::{Limits, PreparedCommand, execute_trusted, unix_ms};
use ai_tool_broker::{Decision, Policy, Rule, Scope};
use std::{error::Error, path::Path, process::ExitCode};

const HELP: &str = "exec-probe --trust-executable-no-sandbox <absolute-executable> <sha256> <absolute-cwd> <timeout-ms> <output-bytes> [--show-output] -- [argv...]\nManual trusted lab only. Runs under your OS account; no sandbox or descendant containment. No inherited environment or stdin. Output content is omitted unless explicitly requested.";

fn parse_hash(value: &str) -> Result<[u8; 32], Box<dyn Error>> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA-256".into());
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)?;
    }
    Ok(hash)
}

async fn run() -> Result<bool, Box<dyn Error>> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().map_err(|_| "non-UTF8 argument"))
        .collect::<Result<_, _>>()?;
    if args.is_empty() || (args.len() == 1 && args[0] == "--help") {
        println!("{HELP}");
        return Ok(true);
    }
    if args.len() < 7 || args[0] != "--trust-executable-no-sandbox" {
        return Err("explicit manual trust flag and all parameters required; see --help".into());
    }
    let show = args.get(6).is_some_and(|s| s == "--show-output");
    let separator = if show { 7 } else { 6 };
    if args.get(separator).map(String::as_str) != Some("--") {
        return Err("missing argv separator --".into());
    }
    // These are synthetic lab identifiers, NOT authenticated OS identities.
    let scope = Scope {
        owner: OwnerId::parse("manual-operator")?,
        workspace: WorkspaceId::parse("disposable-lab")?,
        project: None,
        conversation: None,
    };
    let spec = PreparedCommand::new(
        scope,
        Path::new(&args[1]),
        Path::new(&args[3]),
        args[separator + 1..].to_vec(),
        parse_hash(&args[2])?,
        Limits {
            timeout_ms: args[4].parse()?,
            output_bytes: args[5].parse()?,
        },
    )?;
    let request = spec.request();
    let policy = Policy::new(vec![Rule {
        scope: request.scope.clone(),
        action: request.action,
        decision: Decision::Ask,
        fingerprint: Some(request.fingerprint),
    }]);
    let now = unix_ms()?;
    let approval = policy
        .approve(
            request,
            now,
            now.checked_add(30_000).ok_or("clock overflow")?,
        )
        .map_err(|_| "approval rejected")?;
    let authorization = policy
        .authorize(request, Some(approval), unix_ms()?)
        .map_err(|_| "authorization rejected")?;
    let result = execute_trusted(spec, authorization, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    let report = serde_json::json!({"outcome":format!("{:?}",result.outcome), "exit_code":result.exit_code,"success":result.success,"elapsed_ms":result.elapsed_ms,
        "stdout_bytes":result.stdout.len(),"stderr_bytes":result.stderr.len(), "spawned":result.spawned,"direct_child_reaped":result.direct_child_reaped,
        "sandbox":false,"descendant_containment":false,
        "stdout_lossy":if show {Some(String::from_utf8_lossy(&result.stdout))}else{None}, "stderr_lossy":if show {Some(String::from_utf8_lossy(&result.stderr))}else{None}});
    println!("{}", serde_json::to_string(&report)?);
    Ok(result.success)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(_) => {
            eprintln!(
                "exec-probe rejected or failed; check --help, trusted paths, digest and limits"
            );
            ExitCode::from(2)
        }
    }
}
