//! Native, capability-free skill script interpreter. This is intentionally a
//! small declarative format, NOT Python, shell, JavaScript or a general OS
//! sandbox. No filesystem, network, environment, clock reads from scripts,
//! subprocesses, plugins, recursion, loops or dynamic evaluation.
use super::{
    Library, Result, Selection,
    script_journal::{Completed, Journal, JournalError, Outcome, Report, Stop},
    scripts::{Limits, OwnedExecution, Plan},
    store::Version,
};
use crate::skills::{Activation, Error, studio::ResourceKind};
use ai_domain::RunId;
use ai_tool_broker::{Approval, Policy, Scope};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use tokio::{
    sync::watch,
    task::yield_now,
    time::{Duration, Instant},
};

pub const PROFILE: &str = "rust-ai-restricted-v1";
const SUFFIX: &str = ".skill.json";
const MAX_PROGRAM: usize = 64 * 1024;
const MAX_STEPS: usize = 256;
const MAX_TEXT: usize = 4096;

/// This version identifier binds the exact closed instruction set and its
/// security contract. Bump when semantics or capabilities change.
pub fn binding() -> [u8; 32] {
    Sha256::digest(b"rust-ai-restricted-v1;emit;emit_arg;hash_arg;require_arg;exit;no-ambient-capabilities;bounded-256").into()
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    version: u8,
    steps: Vec<Step>,
}
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stream {
    Stdout,
    Stderr,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Emit { stream: Stream, text: String },
    EmitArg { stream: Stream, index: usize },
    HashArg { stream: Stream, index: usize },
    RequireArg { index: usize, equals: String },
    Exit { code: u8 },
}
fn text_ok(text: &str) -> bool {
    text.len() <= MAX_TEXT
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}
fn parse(bytes: &[u8], args: &[String]) -> Result<Program> {
    if bytes.is_empty() || bytes.len() > MAX_PROGRAM || args.len() > 64 {
        return Err(Error::Limit);
    }
    if args.iter().any(|a| !text_ok(a)) {
        return Err(Error::Invalid);
    }
    if args.iter().map(String::len).sum::<usize>() > 16 * 1024 {
        return Err(Error::Limit);
    }
    let program: Program = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    if program.version != 1 || program.steps.is_empty() {
        return Err(Error::Invalid);
    }
    if program.steps.len() > MAX_STEPS {
        return Err(Error::Limit);
    }
    let last = program.steps.len() - 1;
    for (i, step) in program.steps.iter().enumerate() {
        let valid = match step {
            Step::Emit { text, .. } => text_ok(text),
            Step::EmitArg { index, .. } | Step::HashArg { index, .. } => *index < args.len(),
            Step::RequireArg { index, equals } => *index < args.len() && text_ok(equals),
            Step::Exit { .. } => i == last,
        };
        if !valid {
            return Err(Error::Invalid);
        }
    }
    if !matches!(program.steps.last(), Some(Step::Exit { .. })) {
        return Err(Error::Invalid);
    }
    Ok(program)
}
fn supported_path(path: &str) -> bool {
    path.starts_with("scripts/") && path.ends_with(SUFFIX)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preview {
    pub steps: usize,
    /// Maximum literal/argument output before the final exit, regardless of
    /// assertions. Does not expose argument or script contents.
    pub max_output_bytes: usize,
}
pub fn preview(bytes: &[u8], args: &[String]) -> Result<Preview> {
    let program = parse(bytes, args)?;
    let mut total = 0usize;
    for step in &program.steps {
        let size = match step {
            Step::Emit { text, .. } => text.len(),
            Step::EmitArg { index, .. } => args[*index].len(),
            Step::HashArg { .. } => 64,
            _ => 0,
        };
        total = total.checked_add(size).ok_or(Error::Limit)?;
    }
    Ok(Preview {
        steps: program.steps.len(),
        max_output_bytes: total,
    })
}
/// Host explicitly selects the reviewed resource and a restricted profile.
/// Unsupported script formats fail closed instead of being sent to a shell.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    library: &Library,
    scope: &Scope,
    selection: &Selection,
    path: &str,
    args: Vec<String>,
    run: RunId,
    attempt: u64,
    limits: Limits,
) -> Result<(Plan, Preview)> {
    if !supported_path(path) {
        return Err(Error::Unavailable);
    }
    let entry = library.selected(scope, selection, Activation::Manual)?;
    if !entry
        .review
        .resources
        .iter()
        .any(|r| r.path == path && r.kind == ResourceKind::Script)
    {
        return Err(Error::Unavailable);
    }
    let resource = entry
        .package
        .resources
        .iter()
        .find(|r| r.path == path)
        .ok_or(Error::Integrity)?;
    let review = preview(&resource.bytes, &args)?;
    if review.max_output_bytes > limits.output_bytes {
        return Err(Error::Limit);
    }
    let plan = Plan::prepare(
        library,
        scope,
        selection,
        path,
        PROFILE,
        binding(),
        args,
        run,
        attempt,
        limits,
    )?;
    Ok((plan, review))
}
fn append(report: &mut Report, stream: Stream, bytes: &[u8], limit: usize) -> bool {
    let Some(total) = report
        .stdout
        .len()
        .checked_add(report.stderr.len())
        .and_then(|n| n.checked_add(bytes.len()))
    else {
        return false;
    };
    if total > limit {
        return false;
    }
    match stream {
        Stream::Stdout => report.stdout.extend_from_slice(bytes),
        Stream::Stderr => report.stderr.extend_from_slice(bytes),
    }
    true
}
fn stopped(stop: &watch::Receiver<Option<Stop>>, deadline: Instant) -> Option<Outcome> {
    match *stop.borrow() {
        Some(Stop::Timeout) => Some(Outcome::TimedOut),
        Some(_) => Some(Outcome::Cancelled),
        None if Instant::now() >= deadline => Some(Outcome::TimedOut),
        None => None,
    }
}
async fn execute(job: OwnedExecution, stop: watch::Receiver<Option<Stop>>) -> Result<Report> {
    if job.interpreter_profile != PROFILE
        || job.executor_binding != binding()
        || !supported_path(&job.path)
    {
        return Err(Error::Unavailable);
    }
    let program = parse(&job.script, &job.args)?;
    let deadline = Instant::now() + Duration::from_millis(job.limits.timeout_ms);
    // No OS process or child is ever created; cleanup is by construction.
    let mut report = Report {
        outcome: Outcome::Failed,
        process_tree_reaped: true,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    for step in program.steps {
        yield_now().await;
        if let Some(outcome) = stopped(&stop, deadline) {
            report.outcome = outcome;
            return Ok(report);
        }
        let ok = match step {
            Step::Emit { stream, text } => append(
                &mut report,
                stream,
                text.as_bytes(),
                job.limits.output_bytes,
            ),
            Step::EmitArg { stream, index } => append(
                &mut report,
                stream,
                job.args[index].as_bytes(),
                job.limits.output_bytes,
            ),
            Step::HashArg { stream, index } => {
                let mut hex = String::with_capacity(64);
                for byte in Sha256::digest(job.args[index].as_bytes()) {
                    write!(&mut hex, "{byte:02x}").map_err(|_| Error::Integrity)?;
                }
                append(&mut report, stream, hex.as_bytes(), job.limits.output_bytes)
            }
            Step::RequireArg { index, equals } => {
                if job.args[index] != equals {
                    report.outcome = Outcome::Exited(2);
                    return Ok(report);
                }
                true
            }
            Step::Exit { code } => {
                report.outcome = Outcome::Exited(i32::from(code));
                return Ok(report);
            }
        };
        if !ok {
            report.outcome = Outcome::OutputLimit;
            return Ok(report);
        }
    }
    Err(Error::Integrity)
}
/// Run the built-in executor through the same approval, durable claim,
/// cancellation, revocation and reconciliation path as other scripts.
/// The host still authenticates the user and supplies a live policy check.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    journal: &Journal<'_>,
    plan: Plan,
    expected: Version,
    member: impl Fn(&Scope) -> bool,
    policy: &Policy,
    approval: Approval,
    now: impl Fn() -> u64,
    live: impl Fn() -> bool,
) -> std::result::Result<Completed, JournalError> {
    journal
        .execute(
            plan,
            expected,
            member,
            binding(),
            policy,
            approval,
            now,
            live,
            execute,
        )
        .await
}
