#![cfg(target_os = "linux")]

use fs2::FileExt;
use serde_json::Value;
use std::{
    error::Error,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};

type TestResult = Result<(), Box<dyn Error>>;
const DATA: &str = "agent-catalog.v1.json";
const PROFILE: &str = r#"{"id":"reader","role":"reviewer","local_model":"fixture","tools":["read"],"node":{"pinned":8}}"#;
const EDIT: &str = r#"{"id":"reader","role":"researcher","local_model":"new-fixture","tools":["search"],"node":"automatic"}"#;

fn directory() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

fn command(dir: &Path, action: &str, owner: &str, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai-daemon"));
    command
        .args(["lab-agent-catalog", action])
        .arg(dir)
        .args([owner, "workspace", "project", "chat"])
        .args(args);
    command
}

fn result(
    dir: &Path,
    action: &str,
    owner: &str,
    args: &[&str],
    input: Option<&str>,
) -> io::Result<Output> {
    let mut cmd = command(dir, action, owner, args);
    if let Some(input) = input {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut writer = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("stdin"))?;
        writer.write_all(input.as_bytes())?;
        drop(writer);
        child.wait_with_output()
    } else {
        cmd.output()
    }
}

fn good(output: Output) -> Result<String, Box<dyn Error>> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn show(dir: &Path) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&good(result(
        dir,
        "show",
        "owner",
        &[],
        None,
    )?)?)?)
}

#[test]
fn catalog_crud_survives_separate_processes_and_delete_is_not_replayed() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    assert!(!result(dir, "show", "owner", &[], None)?.status.success());
    assert_eq!(
        good(result(dir, "init", "owner", &[], None)?)?.trim(),
        "revision=0"
    );
    assert_eq!(
        good(result(dir, "create", "owner", &["0"], Some(PROFILE))?)?.trim(),
        "revision=1"
    );
    assert_eq!(show(dir)?["profiles"][0]["node"]["pinned"], 8);
    assert_eq!(
        good(result(dir, "update", "owner", &["1"], Some(EDIT))?)?.trim(),
        "revision=2"
    );
    let edited = show(dir)?;
    assert_eq!(edited["revision"], 2);
    assert_eq!(edited["profiles"][0]["local_model"], "new-fixture");
    assert_eq!(edited["profiles"][0]["tools"][0], "search");
    let contents = fs::read(dir.join(DATA))?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert!(
        !result(dir, "update", "owner", &["1"], Some(PROFILE))?
            .status
            .success()
    );
    assert!(
        !result(dir, "remove", "owner", &["2", "reader"], None)?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, contents);
    good(result(
        dir,
        "remove",
        "owner",
        &["2", "reader", "--confirm"],
        None,
    )?)?;
    assert_eq!(show(dir)?["profiles"].as_array().map(Vec::len), Some(0));
    assert_eq!(show(dir)?["revision"], 3);
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    assert!(!dir.join("state.sqlite3").exists());
    Ok(())
}

#[test]
fn catalog_rejects_foreign_scope_invalid_permissions_and_corrupt_file() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    let original = fs::read(dir.join(DATA))?;
    assert!(
        !result(dir, "show", "other-owner", &[], None)?
            .status
            .success()
    );
    let elevated = PROFILE.replace("\"read\"", "\"replace\"");
    assert!(
        !result(dir, "create", "owner", &["0"], Some(&elevated))?
            .status
            .success()
    );
    let extra_field = PROFILE.replace("\"id\"", "\"grant\":true,\"id\"");
    assert!(
        !result(dir, "create", "owner", &["0"], Some(&extra_field))?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, original);
    fs::write(dir.join(DATA), b"{\"version\":2}")?;
    assert!(!result(dir, "show", "owner", &[], None)?.status.success());
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, b"{\"version\":2}");
    Ok(())
}

#[test]
fn catalog_refuses_unsafe_targets_and_preserves_cooperative_concurrency() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    let outside = directory()?;
    let target = outside.path().join("elsewhere");
    fs::write(&target, b"sentinel")?;
    symlink(&target, dir.join(DATA))?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert_eq!(fs::read(target)?, b"sentinel");
    assert!(!dir.join("agent-catalog.lock").exists());
    fs::remove_file(dir.join(DATA))?;
    fs::write(dir.join("instance.lock"), b"keep")?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert_eq!(fs::read(dir.join("instance.lock"))?, b"keep");
    fs::remove_file(dir.join("instance.lock"))?;
    good(result(dir, "init", "owner", &[], None)?)?;

    let lock = File::options()
        .read(true)
        .write(true)
        .open(dir.join("agent-catalog.lock"))?;
    FileExt::try_lock_exclusive(&lock)?;
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    FileExt::unlock(&lock)?;
    assert_eq!(show(dir)?["revision"], 0);
    good(result(dir, "create", "owner", &["0"], Some(PROFILE))?)?;
    assert_eq!(show(dir)?["revision"], 1);
    Ok(())
}

fn host_scope() -> Result<ai_tool_broker::Scope, Box<dyn Error>> {
    use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
    Ok(ai_tool_broker::Scope {
        owner: OwnerId::parse("owner")?,
        workspace: WorkspaceId::parse("workspace")?,
        project: Some(ProjectId::parse("project")?),
        conversation: Some(ConversationId::parse("chat")?),
    })
}

fn queued(
    epoch: u8,
    token_budget: u64,
) -> Result<ai_agent_core::delegation::orchestration::Coordinator, Box<dyn Error>> {
    queued_snapshot(epoch, token_budget, [1; 32], 100, "fixture")
}

fn queued_snapshot(
    epoch: u8,
    token_budget: u64,
    snapshot: [u8; 32],
    ttl: u64,
    model: &str,
) -> Result<ai_agent_core::delegation::orchestration::Coordinator, Box<dyn Error>> {
    use ai_agent_core::delegation::{Access, Task};
    use ai_domain::RunId;
    use std::collections::BTreeSet;

    let scope = host_scope()?;
    let parent = RunId::parse("review-run")?;
    let mut coordinator = empty_coordinator(epoch, ttl, model)?;
    coordinator
        .submit_batch(
            &scope,
            &parent,
            vec![Task {
                id: "task".into(),
                agent: "reader".into(),
                goal: "private task text".into(),
                acceptance: "private criteria".into(),
                snapshot,
                dependencies: Vec::new(),
                tools: BTreeSet::new(),
                access: Access::ReadOnly,
                tokens: token_budget,
                deadline_ms: ttl - 10,
            }],
        )
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok(coordinator)
}

fn empty_coordinator(
    epoch: u8,
    ttl: u64,
    model: &str,
) -> Result<ai_agent_core::delegation::orchestration::Coordinator, Box<dyn Error>> {
    use ai_agent_core::delegation::{
        Access, Agent, Delegation, Limits, Model, Role, orchestration::Coordinator,
    };
    use ai_domain::RunId;
    use std::collections::BTreeSet;
    let scope = host_scope()?;
    let parent = RunId::parse("review-run")?;
    let dag = Delegation::new(
        scope.clone(),
        parent.clone(),
        Limits {
            tasks: 4,
            parallel: 2,
            tokens: 100,
            deadline_ms: ttl,
            result_bytes: 256,
        },
        BTreeSet::new(),
        Access::ReadOnly,
        vec![Agent {
            id: "reader".into(),
            role: Role::Reviewer,
            model: Model::Local {
                model: model.into(),
            },
            tools: BTreeSet::new(),
            access: Access::ReadOnly,
        }],
    )
    .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok(Coordinator::new(dag, [epoch; 32]).map_err(core_error)?)
}

fn capture(
    epoch: u8,
    token_budget: u64,
) -> Result<ai_agent_core::delegation::orchestration::history::CapturedRun, Box<dyn Error>> {
    let scope = host_scope()?;
    let parent = ai_domain::RunId::parse("review-run")?;
    let mut coordinator = queued(epoch, token_budget)?;
    coordinator
        .cancel_all(&scope, &parent)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok(coordinator
        .seal_history(&scope, &parent)
        .map_err(|e| io::Error::other(format!("{e:?}")))?)
}

#[test]
fn archived_run_is_idempotent_and_visible_from_a_fresh_cli_process() -> TestResult {
    use ai_daemon::agent_catalog::record_history;

    let tmp = directory()?;
    let dir = tmp.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    assert_eq!(
        good(result(dir, "history", "owner", &[], None)?)?.trim(),
        r#"{"runs":[]}"#
    );
    let scope = host_scope()?;
    let archive = capture(1, 10)?;
    record_history(dir, &scope, &archive)?;
    record_history(dir, &scope, &archive)?;
    let conflict = capture(1, 12)?;
    let conflict_result = record_history(dir, &scope, &conflict);
    assert!(
        matches!(
            conflict_result,
            Err(ai_daemon::agent_catalog::Error::HistoryConflict)
        ),
        "{conflict_result:?}"
    );
    record_history(dir, &scope, &capture(2, 20)?)?;
    let view = good(result(dir, "history", "owner", &[], None)?)?;
    let json: Value = serde_json::from_str(&view)?;
    assert_eq!(json["runs"].as_array().map(Vec::len), Some(2));
    assert_ne!(json["runs"][0]["key"], json["runs"][1]["key"]);
    assert_eq!(json["runs"][0]["tasks"][0]["outcome"], "cancelled");
    assert_eq!(json["runs"][0]["tasks"][0]["token_budget"], 10);
    assert!(json["runs"][0]["tasks"][0]["reported_tokens"].is_null());
    assert!(!view.contains("private task text"));
    assert!(!view.contains("private criteria"));
    assert!(
        !result(dir, "history", "other-owner", &[], None)?
            .status
            .success()
    );

    // Profile edits do not rewrite or replay the history.
    good(result(dir, "create", "owner", &["0"], Some(PROFILE))?)?;
    good(result(
        dir,
        "remove",
        "owner",
        &["1", "reader", "--confirm"],
        None,
    )?)?;
    assert_eq!(good(result(dir, "history", "owner", &[], None)?)?, view);
    Ok(())
}

#[test]
fn corrupted_archive_is_not_silently_discarded_or_overwritten() -> TestResult {
    use ai_daemon::agent_catalog::record_history;

    let tmp = directory()?;
    let dir = tmp.path();
    let scope = host_scope()?;
    good(result(dir, "init", "owner", &[], None)?)?;
    record_history(dir, &scope, &capture(1, 10)?)?;
    let path = dir.join("delegation-history.v1.json");
    fs::write(&path, br#"{"version":50,"runs":[]}"#)?;
    assert!(!result(dir, "history", "owner", &[], None)?.status.success());
    assert!(record_history(dir, &scope, &capture(2, 10)?).is_err());
    assert_eq!(fs::read(path)?, br#"{"version":50,"runs":[]}"#);
    Ok(())
}

fn launched_intent(
    epoch: u8,
    fence: u8,
) -> Result<
    (
        ai_agent_core::delegation::orchestration::Coordinator,
        ai_agent_core::delegation::orchestration::Dispatch,
    ),
    Box<dyn Error>,
> {
    launched_for(epoch, fence, [1; 32], 100, false)
}

fn launched_for(
    epoch: u8,
    fence: u8,
    snapshot: [u8; 32],
    ttl: u64,
    local: bool,
) -> Result<
    (
        ai_agent_core::delegation::orchestration::Coordinator,
        ai_agent_core::delegation::orchestration::Dispatch,
    ),
    Box<dyn Error>,
> {
    let runtime = if local {
        (
            ai_daemon::delegation_worker::WORKER,
            ai_daemon::delegation_worker::profile_digest(),
        )
    } else {
        ("case-worker", [7; 32])
    };
    placed(
        epoch, fence, snapshot, ttl, local, runtime, [6; 32], [8; 32], 10,
    )
}

#[allow(clippy::too_many_arguments)]
fn placed(
    epoch: u8,
    fence: u8,
    snapshot: [u8; 32],
    ttl: u64,
    local: bool,
    runtime: (&str, [u8; 32]),
    model_digest: [u8; 32],
    configuration: [u8; 32],
    tokens: u64,
) -> Result<
    (
        ai_agent_core::delegation::orchestration::Coordinator,
        ai_agent_core::delegation::orchestration::Dispatch,
    ),
    Box<dyn Error>,
> {
    use ai_agent_core::delegation::{Model, orchestration as o};
    use ai_domain::{EvidenceId, RunId};
    use std::collections::BTreeSet;

    let scope = host_scope()?;
    let parent = RunId::parse("review-run")?;
    let model = if runtime.0 == ai_daemon::delegation_worker::WORKER {
        ai_daemon::delegation_worker::PROFILE_MODEL
    } else {
        "fixture"
    };
    let mut coordinator = queued_snapshot(epoch, tokens, snapshot, ttl, model)?;
    let candidate = o::Candidate {
        id: 1,
        node: 7,
        node_epoch: [5; 32],
        local_host: None,
        cpu_partition: None,
        worker: runtime.0.into(),
        location: if local {
            o::Location::LocalSecondary
        } else {
            o::Location::Remote
        },
        backend: o::Backend::Cpu,
        model: Model::Local {
            model: model.into(),
        },
        model_digest,
        runtime_digest: runtime.1,
        configuration,
        policy_revision: [3; 32],
        quality_policy: [4; 32],
        evidence: EvidenceId::parse("candidate")?,
        observed_ms: 0,
        context_tokens: 32,
        quality_accepted: true,
        snapshot,
        snapshot_available: true,
        tools: BTreeSet::new(),
        isolated_write: false,
        ready: true,
        resources_available: true,
        principal_protected: false,
        estimated_ms: o::Timing {
            generation: 1,
            queue: 0,
            sync: 0,
            load: 0,
            prefill: 0,
            tools: 0,
            verification: 0,
            rework: 0,
        },
    };
    let reservation = o::Reservation {
        epoch: [epoch; 32],
        scope: scope.clone(),
        parent: parent.clone(),
        task: "task".into(),
        snapshot,
        candidate: candidate.id,
        candidate_evidence: candidate.evidence.clone(),
        node: candidate.node,
        node_epoch: candidate.node_epoch,
        cpu_partition: None,
        worker: candidate.worker.clone(),
        backend: candidate.backend,
        quality_policy: candidate.quality_policy,
        model_digest: candidate.model_digest,
        runtime_digest: candidate.runtime_digest,
        configuration: candidate.configuration,
        policy_revision: candidate.policy_revision,
        fence: [fence; 32],
        deadline_ms: ttl - 20,
        evidence: EvidenceId::parse("reservation-evidence")?,
    };
    let rules = o::Constraints {
        choice: o::Choice::RemoteFirst,
        allow_local_secondary: local,
        allow_principal: false,
        policy_revision: candidate.policy_revision,
        quality_policy: candidate.quality_policy,
        context_tokens: 1,
        max_observation_age_ms: 20,
    };
    let dispatch = coordinator
        .start(
            &scope,
            &parent,
            "task",
            &[candidate],
            rules,
            reservation,
            true,
        )
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok((coordinator, dispatch))
}

fn recovery(dir: &Path) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&good(result(
        dir,
        "recovery",
        "owner",
        &[],
        None,
    )?)?)?)
}

fn catalog_status(dir: &Path, args: &[&str]) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&good(result(
        dir, "status", "owner", args, None,
    )?)?)?)
}

fn bound_status_instance() -> Result<tempfile::TempDir, Box<dyn Error>> {
    let dir = directory()?;
    for (verb, args) in [
        ("init", vec![]),
        ("bind-local-owner", vec!["owner"]),
        ("lab-create-workspace", vec!["workspace"]),
        ("lab-create-project", vec!["project", "workspace"]),
        ("lab-create-chat", vec!["chat"]),
        ("lab-create-chat", vec!["other"]),
        ("lab-bind-project", vec!["chat", "project"]),
        ("lab-bind-project", vec!["other", "project"]),
    ] {
        good(
            Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
                .arg(verb)
                .arg(dir.path())
                .args(args)
                .output()?,
        )?;
    }
    Ok(dir)
}

fn owner_status(instance: &Path, chat: &str, catalog: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .arg("subagents")
        .arg(instance)
        .arg(chat)
        .arg(catalog)
        .arg("status")
        .args(args)
        .output()
}

fn owner_status_json(
    instance: &Path,
    catalog: &Path,
    args: &[&str],
) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&good(owner_status(
        instance, "chat", catalog, args,
    )?)?)?)
}

#[test]
fn status_is_paginated_scoped_and_contains_only_archive_metadata() -> TestResult {
    use ai_daemon::agent_catalog::record_history;
    use std::collections::BTreeSet;

    let tmp = directory()?;
    let dir = tmp.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    assert_eq!(
        catalog_status(dir, &[])?,
        serde_json::json!({
            "version": 1, "view": "index", "runs": [], "next_after": null
        })
    );
    let scope = host_scope()?;
    for epoch in 1..=34 {
        record_history(dir, &scope, &capture(epoch, 10)?)?;
    }
    let history_path = dir.join("delegation-history.v1.json");
    let before = fs::read(&history_path)?;
    let first = catalog_status(dir, &[])?;
    let cursor = first["next_after"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing cursor"))?;
    let second = catalog_status(dir, &["--after", cursor])?;
    assert_eq!(first["runs"].as_array().map(Vec::len), Some(32));
    assert_eq!(second["runs"].as_array().map(Vec::len), Some(2));
    assert!(second["next_after"].is_null());
    let keys: BTreeSet<_> = [&first, &second]
        .into_iter()
        .filter_map(|view| view["runs"].as_array())
        .flatten()
        .filter_map(|row| row["run_key"].as_str())
        .collect();
    assert_eq!(keys.len(), 34);
    assert_eq!(keys.iter().nth(31).copied(), Some(cursor));
    assert!(catalog_status(dir, &["--run", &"f".repeat(64)])?["run"].is_null());
    assert!(
        !result(dir, "status", "other-owner", &["--run", cursor], None)?
            .status
            .success()
    );
    assert!(
        !result(dir, "status", "owner", &["--after", "malformed"], None)?
            .status
            .success()
    );
    let detail = catalog_status(dir, &["--run", cursor])?;
    assert_eq!(detail["run"]["fully_archived"], true);
    assert_eq!(detail["run"]["recorded_tasks"], 1);
    assert_eq!(
        detail["run"]["tasks"][0],
        serde_json::json!({
            "task": "task", "agent": "reader", "node": null, "token_budget": 10,
            "reported_tokens": null, "outcome": "cancelled", "process": null, "source": "archive"
        })
    );
    assert_eq!(fs::read(&history_path)?, before);
    assert!(!dir.join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[test]
fn intent_recovery_child_fixture() -> TestResult {
    let Some(dir) = std::env::var_os("RUSTOLLAMA_F15_TEST_RECOVERY_DIR") else {
        return Ok(());
    };
    let scope = host_scope()?;
    let parent = ai_domain::RunId::parse("review-run")?;
    let (coordinator, dispatch) = launched_intent(1, 10)?;
    let captured = coordinator
        .checkpoint_dispatch(&scope, &parent, &dispatch)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    ai_daemon::agent_catalog::record_dispatch_intent(Path::new(&dir), &scope, &captured)?;
    println!("\nF15::intent persisted");
    io::stdout().flush()?;
    loop {
        std::thread::park();
    }
}

#[test]
fn killing_the_intent_writer_leaves_only_an_unresolved_review_record() -> TestResult {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;

    let tmp = directory()?;
    let dir = tmp.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "intent_recovery_child_fixture", "--nocapture"])
        .env("RUSTOLLAMA_F15_TEST_RECOVERY_DIR", dir)
        .stdout(Stdio::piped())
        .spawn()?;
    let reader = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout"))?;
    let saved = BufReader::new(reader)
        .lines()
        .map_while(Result::ok)
        .any(|line| line.trim().ends_with("F15::intent persisted"));
    child.kill()?;
    let status = child.wait()?;
    assert_eq!(status.signal(), Some(9));
    assert!(saved);

    let view = recovery(dir)?;
    assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(1));
    assert_eq!(view["unresolved"][0]["task"], "task");
    assert_eq!(view["terminal_intents"], 0);
    assert_eq!(view["replay_allowed"], false);
    assert!(!view.to_string().contains("case-worker"));
    assert_eq!(recovery(dir)?, view);
    Ok(())
}

#[test]
fn only_history_with_the_exact_dispatch_accounts_for_an_intent() -> TestResult {
    use ai_agent_core::delegation::{Completion, orchestration::Release};
    use ai_daemon::agent_catalog::{Error as HostError, record_dispatch_intent, record_history};
    use ai_domain::{EvidenceId, RunId};

    let tmp = directory()?;
    let dir = tmp.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    let scope = host_scope()?;
    let parent = RunId::parse("review-run")?;
    let (mut original, dispatch) = launched_intent(1, 10)?;
    let captured = original
        .checkpoint_dispatch(&scope, &parent, &dispatch)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    record_dispatch_intent(dir, &scope, &captured)?;
    assert!(matches!(
        record_dispatch_intent(dir, &scope, &captured),
        Err(HostError::IntentConflict)
    ));

    let finalize = |mut coordinator: ai_agent_core::delegation::orchestration::Coordinator,
                    dispatch: ai_agent_core::delegation::orchestration::Dispatch|
     -> Result<_, Box<dyn Error>> {
        coordinator
            .cancel_all(&scope, &parent)
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        coordinator
            .confirm_stop(
                &scope,
                &parent,
                Release {
                    reservation: dispatch.reservation,
                    evidence: EvidenceId::parse("terminal-evidence")?,
                    resources_released: true,
                    effects_resolved: true,
                },
                Completion::Cancelled,
            )
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        Ok(coordinator
            .seal_history(&scope, &parent)
            .map_err(|e| io::Error::other(format!("{e:?}")))?)
    };

    let (next_run, next_dispatch) = launched_intent(2, 12)?;
    let next_capture = next_run
        .checkpoint_dispatch(&scope, &parent, &next_dispatch)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    assert!(matches!(
        record_dispatch_intent(dir, &scope, &next_capture),
        Err(HostError::IntentConflict)
    ));
    let (wrong, wrong_dispatch) = launched_intent(1, 11)?;
    assert!(matches!(
        record_history(dir, &scope, &finalize(wrong, wrong_dispatch)?),
        Err(HostError::IntentConflict)
    ));
    assert_eq!(recovery(dir)?["terminal_intents"], 0);
    assert!(original.seal_history(&scope, &parent).is_err());
    let index = catalog_status(dir, &[])?;
    let key = index["runs"][0]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    assert_eq!(index["runs"][0]["terminal_tasks"], 0);
    let status = catalog_status(dir, &["--run", key])?;
    assert_eq!(status["run"]["tasks"][0]["source"], "dispatch_intent");
    assert!(status["run"]["tasks"][0]["outcome"].is_null());
    assert!(status["run"]["tasks"][0]["reported_tokens"].is_null());
    assert!(status["run"]["tasks"][0]["process"].is_null());
    assert!(!status.to_string().contains("fingerprint"));
    let closed = finalize(original, dispatch)?;
    record_history(dir, &scope, &closed)?;
    let history = dir.join("delegation-history.v1.json");
    let original = fs::read(&history)?;
    let mut conflicting: Value = serde_json::from_slice(&original)?;
    conflicting["runs"][0]["tasks"][0]["token_budget"] = serde_json::json!(42);
    fs::write(&history, serde_json::to_vec(&conflicting)?)?;
    assert!(!result(dir, "status", "owner", &[], None)?.status.success());
    assert!(
        !result(dir, "status", "owner", &["--run", key], None)?
            .status
            .success()
    );
    fs::write(&history, original)?;
    let status = catalog_status(dir, &["--run", key])?;
    assert_eq!(status["run"]["fully_archived"], true);
    assert_eq!(status["run"]["tasks"][0]["outcome"], "cancelled");

    let view = recovery(dir)?;
    assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(0));
    assert_eq!(view["terminal_intents"], 1);
    assert_eq!(view["replay_allowed"], false);
    assert!(record_dispatch_intent(dir, &scope, &captured).is_err());
    record_dispatch_intent(dir, &scope, &next_capture)?;
    assert_eq!(
        recovery(dir)?["unresolved"].as_array().map(Vec::len),
        Some(1)
    );
    Ok(())
}

fn daemon_exec() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ai-daemon"))
}

fn core_error(error: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("{error:?}"))
}

const SNAPSHOT: &[u8] = "private fixture\r\n\nárbol\n".as_bytes();

#[tokio::test]
async fn local_worker_is_reaped_then_reviewed_and_archived_across_processes() -> TestResult {
    use ai_agent_core::delegation::{State, orchestration::Review};
    use ai_daemon::delegation_worker::{self as worker, Outcome};
    use ai_domain::EvidenceId;
    use sha2::{Digest, Sha256};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let snapshot = Sha256::digest(SNAPSHOT).into();
    let (mut coordinator, dispatch) = launched_for(10, 10, snapshot, 10_000, true)?;
    let parent_start = std::time::Instant::now();
    let running = worker::start(
        &mut coordinator,
        dir.path(),
        daemon_exec(),
        &dispatch,
        parent_start,
        SNAPSHOT.into(),
    )
    .map_err(core_error)?;
    let scope = &dispatch.reservation.scope;
    let parent = &dispatch.reservation.parent;
    assert_eq!(
        recovery(dir.path())?["unresolved"].as_array().map(Vec::len),
        Some(1)
    );

    // Same exact dispatch from another supervisor must not launch again.
    let (mut other, same) = launched_for(10, 10, snapshot, 10_000, true)?;
    assert!(matches!(
        worker::start(
            &mut other,
            dir.path(),
            daemon_exec(),
            &same,
            parent_start,
            SNAPSHOT.into()
        ),
        Err(worker::Error::Journal(
            ai_daemon::agent_catalog::Error::IntentConflict
        ))
    ));

    let Outcome::AwaitingReview(inspection) = running
        .finish(&mut coordinator, std::future::pending())
        .await
        .map_err(core_error)?
    else {
        return Err(io::Error::other("expected real inspection").into());
    };
    assert_eq!(
        (
            inspection.bytes,
            inspection.lines,
            inspection.nonblank_lines
        ),
        (SNAPSHOT.len(), 3, 2)
    );
    assert!(
        coordinator
            .active(scope, parent)
            .map_err(core_error)?
            .is_empty()
    );
    assert_eq!(
        coordinator
            .state(scope, parent, "task")
            .map_err(core_error)?,
        State::AwaitingReview
    );
    assert!(coordinator.seal_history(scope, parent).is_err());
    let report = coordinator
        .pending(scope, parent, "task")
        .map_err(core_error)?;
    assert_eq!(report.result.tokens, Some(0));
    let report_bytes = serde_json::to_vec(&inspection)?;
    assert_eq!(
        report.artifacts[0].digest,
        <[u8; 32]>::from(Sha256::digest(report_bytes))
    );
    assert!(
        coordinator
            .aggregate(scope, parent, &["task".into()], snapshot)
            .is_err()
    );
    let review = Review {
        task: "task".into(),
        result_evidence: report.result.evidence.clone(),
        snapshot,
        evidence: EvidenceId::parse("explicit-inspection-review")?,
        accepted: true,
    };
    assert!(
        coordinator
            .review(scope, parent, review.clone(), false)
            .is_err()
    );
    coordinator
        .review(scope, parent, review, true)
        .map_err(core_error)?;
    assert_eq!(
        coordinator
            .aggregate(scope, parent, &["task".into()], snapshot)
            .map_err(core_error)?
            .results
            .len(),
        1
    );
    let sealed = coordinator
        .seal_history(scope, parent)
        .map_err(core_error)?;
    ai_daemon::agent_catalog::record_history(dir.path(), scope, &sealed)?;
    let view = recovery(dir.path())?;
    assert_eq!(view["terminal_intents"], 1);
    assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(0));
    let history = good(result(dir.path(), "history", "owner", &[], None)?)?;
    assert!(!history.contains("private fixture") && !history.contains("árbol"));
    Ok(())
}

#[tokio::test]
async fn local_worker_cancellation_reaps_the_started_child_without_a_result() -> TestResult {
    use ai_agent_core::delegation::State;
    use ai_daemon::delegation_worker::{self as worker, Outcome};
    use sha2::{Digest, Sha256};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (mut coordinator, dispatch) =
        launched_for(11, 11, Sha256::digest(SNAPSHOT).into(), 10_000, true)?;
    let scope = &dispatch.reservation.scope;
    let parent = &dispatch.reservation.parent;
    let running = worker::start(
        &mut coordinator,
        dir.path(),
        daemon_exec(),
        &dispatch,
        std::time::Instant::now(),
        SNAPSHOT.into(),
    )
    .map_err(core_error)?;
    assert_eq!(
        running
            .finish(&mut coordinator, std::future::ready(()))
            .await
            .map_err(core_error)?,
        Outcome::Cancelled
    );
    assert_eq!(
        coordinator
            .state(scope, parent, "task")
            .map_err(core_error)?,
        State::Cancelled
    );
    assert!(
        coordinator
            .active(scope, parent)
            .map_err(core_error)?
            .is_empty()
    );
    assert!(coordinator.pending(scope, parent, "task").is_err());
    let sealed = coordinator
        .seal_history(scope, parent)
        .map_err(core_error)?;
    ai_daemon::agent_catalog::record_history(dir.path(), scope, &sealed)?;
    assert_eq!(recovery(dir.path())?["terminal_intents"], 1);
    Ok(())
}

#[tokio::test]
async fn local_worker_never_launches_for_stale_revision_remote_route_or_expired_admission()
-> TestResult {
    use ai_daemon::delegation_worker::{self as worker, Error};
    use sha2::{Digest, Sha256};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let snapshot = Sha256::digest(SNAPSHOT).into();
    let (mut coordinator, dispatch) = launched_for(12, 12, snapshot, 10_000, true)?;
    let (mut remote, remote_dispatch) = launched_for(13, 13, snapshot, 10_000, false)?;
    let clock = std::time::Instant::now();
    assert!(matches!(
        worker::start(
            &mut coordinator,
            dir.path(),
            daemon_exec(),
            &dispatch,
            clock,
            b"wrong bytes".to_vec()
        ),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        worker::start(
            &mut remote,
            dir.path(),
            daemon_exec(),
            &remote_dispatch,
            clock,
            SNAPSHOT.into()
        ),
        Err(Error::WrongRoute)
    ));
    let old = clock
        .checked_sub(std::time::Duration::from_secs(20))
        .ok_or_else(|| io::Error::other("clock"))?;
    assert!(matches!(
        worker::start(
            &mut coordinator,
            dir.path(),
            daemon_exec(),
            &dispatch,
            old,
            SNAPSHOT.into()
        ),
        Err(Error::Coordinator(_))
    ));
    assert!(!dir.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[tokio::test]
async fn dropped_worker_handle_cannot_be_archived_or_replayed() -> TestResult {
    use ai_daemon::delegation_worker as worker;
    use sha2::{Digest, Sha256};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let snapshot = Sha256::digest(SNAPSHOT).into();
    let (mut coordinator, dispatch) = launched_for(14, 14, snapshot, 10_000, true)?;
    let clock = std::time::Instant::now();
    let running = worker::start(
        &mut coordinator,
        dir.path(),
        daemon_exec(),
        &dispatch,
        clock,
        SNAPSHOT.into(),
    )
    .map_err(core_error)?;
    drop(running);
    assert!(
        coordinator
            .seal_history(&dispatch.reservation.scope, &dispatch.reservation.parent)
            .is_err()
    );
    let (mut new_run, new_dispatch) = launched_for(15, 15, snapshot, 10_000, true)?;
    assert!(matches!(
        worker::start(
            &mut new_run,
            dir.path(),
            daemon_exec(),
            &new_dispatch,
            clock,
            SNAPSHOT.into()
        ),
        Err(worker::Error::Journal(
            ai_daemon::agent_catalog::Error::IntentConflict
        ))
    ));
    let view = recovery(dir.path())?;
    assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(1));
    assert_eq!(view["replay_allowed"], false);
    Ok(())
}

#[tokio::test]
async fn expired_live_lease_reaps_child_but_cannot_publish_output() -> TestResult {
    use ai_agent_core::delegation::State;
    use ai_daemon::delegation_worker::{self as worker, Outcome};
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (mut coordinator, dispatch) =
        launched_for(16, 16, Sha256::digest(SNAPSHOT).into(), 800, true)?;
    let scope = &dispatch.reservation.scope;
    let parent = &dispatch.reservation.parent;
    let clock = Instant::now();
    let running = worker::start(
        &mut coordinator,
        dir.path(),
        daemon_exec(),
        &dispatch,
        clock,
        SNAPSHOT.into(),
    )
    .map_err(core_error)?;
    let expired = clock + Duration::from_millis(dispatch.reservation.deadline_ms + 1);
    tokio::time::sleep_until(expired.into()).await;
    assert_eq!(
        running
            .finish(&mut coordinator, std::future::pending())
            .await
            .map_err(core_error)?,
        Outcome::TimedOut
    );
    assert_eq!(
        coordinator
            .state(scope, parent, "task")
            .map_err(core_error)?,
        State::Cancelled
    );
    assert!(coordinator.pending(scope, parent, "task").is_err());
    let sealed = coordinator
        .seal_history(scope, parent)
        .map_err(core_error)?;
    ai_daemon::agent_catalog::record_history(dir.path(), scope, &sealed)?;
    assert_eq!(recovery(dir.path())?["terminal_intents"], 1);
    Ok(())
}

#[tokio::test]
async fn spawn_failure_keeps_the_attempt_pending_without_retry() -> TestResult {
    use ai_daemon::delegation_worker::{self as worker, Error};
    use sha2::{Digest, Sha256};
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (mut coordinator, dispatch) =
        launched_for(17, 17, Sha256::digest(SNAPSHOT).into(), 10_000, true)?;
    let clock = std::time::Instant::now();
    assert!(matches!(
        worker::start(
            &mut coordinator,
            dir.path(),
            &dir.path().join("missing-executable"),
            &dispatch,
            clock,
            SNAPSHOT.into()
        ),
        Err(Error::Spawn(_))
    ));
    assert!(matches!(
        worker::start(
            &mut coordinator,
            dir.path(),
            daemon_exec(),
            &dispatch,
            clock,
            SNAPSHOT.into()
        ),
        Err(Error::Journal(
            ai_daemon::agent_catalog::Error::IntentConflict
        ))
    ));
    assert_eq!(
        recovery(dir.path())?["unresolved"].as_array().map(Vec::len),
        Some(1)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires the pinned Linux llama.cpp bridge and a GGUF fixture; see F15 ADR"]
async fn real_gguf_delegation_generates_reviews_and_cancels() -> TestResult {
    use ai_agent_core::delegation::{State, orchestration::Review};
    use ai_daemon::inference_worker::{self as worker, Files, Outcome};
    use ai_domain::EvidenceId;
    use sha2::{Digest, Sha256};
    let read = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = read("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = read("RUSTOLLAMA_F15_GGUF")?;
    let runtime_digest = Sha256::digest(fs::read(&executable)?).into();
    let model_digest = Sha256::digest(fs::read(&gguf)?).into();
    assert!(matches!(
        Files::verify(&executable, [1; 32], &gguf, model_digest),
        Err(worker::Error::Identity)
    ));
    let files =
        Files::verify(&executable, runtime_digest, &gguf, model_digest).map_err(core_error)?;
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let prompt = "hello";
    let snapshot = Sha256::digest(prompt.as_bytes()).into();
    let route = (worker::WORKER, runtime_digest);
    let config = worker::configuration();
    let (mut coord, d) = placed(
        19,
        19,
        snapshot,
        10_000,
        true,
        route,
        model_digest,
        config,
        8,
    )?;
    let r = &d.reservation;
    assert!(matches!(
        worker::start(
            &mut coord,
            dir.path(),
            &files,
            &d,
            std::time::Instant::now(),
            "other".into()
        ),
        Err(worker::Error::Invalid)
    ));
    let running = worker::start(
        &mut coord,
        dir.path(),
        &files,
        &d,
        std::time::Instant::now(),
        prompt.into(),
    )
    .map_err(core_error)?;
    assert_eq!(
        recovery(dir.path())?["unresolved"].as_array().map(Vec::len),
        Some(1)
    );
    let outcome = running
        .finish(&mut coord, std::future::pending())
        .await
        .map_err(core_error)?;
    let Outcome::AwaitingReview(g) = outcome else {
        return Err(io::Error::other(format!("runtime did not generate: {outcome:?}")).into());
    };
    assert_eq!(
        (g.prompt_tokens, g.completion_tokens, g.text.as_str()),
        (5, 3, "aaa")
    );
    assert_eq!(
        coord
            .state(&r.scope, &r.parent, &r.task)
            .map_err(core_error)?,
        State::AwaitingReview
    );
    assert!(
        coord
            .active(&r.scope, &r.parent)
            .map_err(core_error)?
            .is_empty()
    );
    let report = coord
        .pending(&r.scope, &r.parent, &r.task)
        .map_err(core_error)?;
    assert_eq!(
        report.result.tokens,
        Some(g.prompt_tokens + g.completion_tokens)
    );
    eprintln!(
        "GGUF proof: prompt={}, completion={}, text_bytes={}",
        g.prompt_tokens,
        g.completion_tokens,
        g.text.len()
    );
    let review = Review {
        task: r.task.clone(),
        result_evidence: report.result.evidence.clone(),
        snapshot,
        evidence: EvidenceId::parse("explicit-gguf-review")?,
        accepted: true,
    };
    coord
        .review(&r.scope, &r.parent, review, true)
        .map_err(core_error)?;
    ai_daemon::agent_catalog::record_history(
        dir.path(),
        &r.scope,
        &coord
            .seal_history(&r.scope, &r.parent)
            .map_err(core_error)?,
    )?;

    for (epoch, budget, cancel) in [(20, 8, true), (21, 2, false)] {
        let (mut coord, d) = placed(
            epoch,
            epoch,
            snapshot,
            10_000,
            true,
            route,
            model_digest,
            config,
            budget,
        )?;
        let r = &d.reservation;
        let running = worker::start(
            &mut coord,
            dir.path(),
            &files,
            &d,
            std::time::Instant::now(),
            prompt.into(),
        )
        .map_err(core_error)?;
        let outcome = running
            .finish(&mut coord, async move {
                if !cancel {
                    std::future::pending::<()>().await;
                }
            })
            .await
            .map_err(core_error)?;
        assert_eq!(
            outcome,
            if cancel {
                Outcome::Cancelled
            } else {
                Outcome::Failed
            }
        );
        assert!(
            coord
                .active(&r.scope, &r.parent)
                .map_err(core_error)?
                .is_empty()
        );
        assert!(coord.pending(&r.scope, &r.parent, &r.task).is_err());
        ai_daemon::agent_catalog::record_history(
            dir.path(),
            &r.scope,
            &coord
                .seal_history(&r.scope, &r.parent)
                .map_err(core_error)?,
        )?;
    }
    assert_eq!(recovery(dir.path())?["terminal_intents"], 3);
    Ok(())
}

type GatewayFixture = (
    ai_agent_core::delegation::orchestration::gateway::Gateway,
    ai_agent_core::delegation::orchestration::gateway::Live,
    ai_agent_core::delegation::orchestration::gateway::Handle,
    ai_agent_core::delegation::orchestration::Dispatch,
);

fn gateway_launch(
    epoch: u8,
    runtime: [u8; 32],
    model: [u8; 32],
    snap: [u8; 32],
) -> Result<GatewayFixture, Box<dyn Error>> {
    use ai_agent_core::delegation::orchestration::{self as o, gateway as g};
    use ai_daemon::inference_worker as worker;
    use ai_domain::EvidenceId;
    let (_, fixture) = placed(
        epoch,
        epoch,
        snap,
        10_000,
        true,
        (worker::WORKER, runtime),
        model,
        worker::configuration(),
        8,
    )?;
    let o::Dispatch {
        reservation,
        candidate,
    } = fixture;
    let session = g::Session {
        provider: [1; 32],
        account: [2; 32],
        thread: [3; 32],
        native_session: [4; 32],
        scope: reservation.scope.clone(),
        parent: reservation.parent.clone(),
        snapshot: snap,
        policy_revision: reservation.policy_revision,
        epoch: reservation.epoch,
        mode: g::Mode::Manual,
        surface: g::Surface::Jobs,
        expires_ms: 10_000,
    };
    let live = g::Live {
        session: session.clone(),
        evidence: EvidenceId::parse("live-fixture")?,
        observed_ms: 0,
        valid_until_ms: 10_000,
        authenticated: true,
        official_surface_authorized: true,
        local_context_authorized: true,
        zero_additional_api_cost: true,
    };
    let mut gateway = g::Gateway::new(
        empty_coordinator(epoch, 10_000, "fixture")?,
        session.clone(),
        Default::default(),
    )
    .map_err(core_error)?;
    let submission = g::Submission {
        version: 1,
        request_id: "native-inference".into(),
        snapshot: snap,
        tasks: vec![g::TaskSpec {
            id: "task".into(),
            agent: "reader".into(),
            goal: "Summarize approved text".into(),
            acceptance: "Review the completion".into(),
            dependencies: vec![],
            tools: vec![],
            isolated_write: false,
            tokens: 8,
            deadline_ms: 9_990,
            test_profile: None,
        }],
    };
    let approval = g::Admission {
        session,
        instance: gateway.instance(),
        submission: submission.fingerprint().map_err(core_error)?,
        evidence: EvidenceId::parse("approved-native")?,
        expires_ms: 9_000,
        user_confirmed: true,
        low_risk_reviewed: false,
    };
    let handle = gateway
        .submit(1, &live, submission, approval)
        .map_err(core_error)?
        .pop()
        .ok_or_else(|| io::Error::other("missing handle"))?;
    let rules = o::Constraints {
        choice: o::Choice::Manual(candidate.id),
        allow_local_secondary: true,
        allow_principal: false,
        policy_revision: reservation.policy_revision,
        quality_policy: reservation.quality_policy,
        context_tokens: 1,
        max_observation_age_ms: 20,
    };
    let dispatch = gateway
        .start(2, &live, &handle, &[candidate], rules, reservation, true)
        .map_err(core_error)?;
    Ok((gateway, live, handle, dispatch))
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gateway_gguf_returns_only_the_explicitly_reviewed_parent_artifact() -> TestResult {
    use ai_agent_core::delegation::{
        State,
        orchestration::{Review, gateway::ExportReview},
    };
    use ai_daemon::inference_worker::{Files, gateway as host};
    use ai_domain::EvidenceId;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};
    let read = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = read("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = read("RUSTOLLAMA_F15_GGUF")?;
    let rt = Sha256::digest(fs::read(&executable)?).into();
    let model = Sha256::digest(fs::read(&gguf)?).into();
    let files = Files::verify(&executable, rt, &gguf, model).map_err(core_error)?;
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let prompt = "hello";
    let snapshot = Sha256::digest(prompt.as_bytes()).into();
    let (mut gateway, live, handle, dispatch) = gateway_launch(22, rt, model, snapshot)?;
    let clock = Instant::now()
        .checked_sub(Duration::from_millis(5))
        .ok_or_else(|| io::Error::other("clock"))?;
    let now = || clock.elapsed().as_millis() as u64;
    let mut bad = handle.clone();
    bad.request = "other-request".into();
    assert!(
        host::start(
            &mut gateway,
            &live,
            &bad,
            &dispatch,
            dir.path(),
            &files,
            clock,
            prompt.into()
        )
        .is_err()
    );
    assert!(!dir.path().join("dispatch-intents.v1.json").exists());
    let run = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        clock,
        prompt.into(),
    )
    .map_err(core_error)?;
    assert_eq!(
        gateway
            .status(now(), &live, &handle)
            .map_err(core_error)?
            .state,
        State::Running
    );
    let host::Outcome::AwaitingReview(output) = run
        .finish(&mut gateway, &live, std::future::pending())
        .await
        .map_err(core_error)?
    else {
        return Err(io::Error::other("no reviewed output").into());
    };
    assert_eq!(output.for_local_review().text, "aaa");
    let mut review = ExportReview {
        session: live.session.clone(),
        task: handle.clone(),
        result_evidence: output.result_evidence().clone(),
        artifact: output.artifact_digest(),
        offset: 0,
        bytes: output.artifact_bytes(),
        evidence: EvidenceId::parse("explicit-return")?,
        expires_ms: 9_999,
        explicitly_authorized: true,
        redaction_verified: true,
    };
    assert!(
        output
            .release_to_parent(&mut gateway, now(), &live, review.clone())
            .is_err()
    );
    gateway
        .review_result(
            now(),
            &live,
            Review {
                task: handle.task.clone(),
                result_evidence: output.result_evidence().clone(),
                snapshot,
                evidence: EvidenceId::parse("accepted-native")?,
                accepted: true,
            },
            true,
        )
        .map_err(core_error)?;
    let mut foreign = review.clone();
    foreign.session.thread = [12; 32];
    assert!(
        output
            .release_to_parent(&mut gateway, now(), &live, foreign)
            .is_err()
    );
    let mut partial = review.clone();
    partial.bytes -= 1;
    assert!(
        output
            .release_to_parent(&mut gateway, now(), &live, partial)
            .is_err()
    );
    review.explicitly_authorized = false;
    assert!(
        output
            .release_to_parent(&mut gateway, now(), &live, review.clone())
            .is_err()
    );
    review.explicitly_authorized = true;
    let mut wrong_gateway = gateway_launch(22, rt, model, snapshot)?.0;
    assert!(
        output
            .release_to_parent(&mut wrong_gateway, now(), &live, review.clone())
            .is_err()
    );
    let bytes = output
        .release_to_parent(&mut gateway, now(), &live, review.clone())
        .map_err(core_error)?;
    let json: Value = serde_json::from_slice(bytes)?;
    assert_eq!(json["text"], "aaa");
    assert_eq!(json["completion_tokens"], 3);
    assert!(
        output
            .release_to_parent(&mut gateway, now(), &live, review)
            .is_err()
    );
    ai_daemon::agent_catalog::record_history(
        dir.path(),
        &live.session.scope,
        &gateway.seal_history(now(), &live).map_err(core_error)?,
    )?;

    let (mut next, live, handle, dispatch) = gateway_launch(23, rt, model, snapshot)?;
    let run = host::start(
        &mut next,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        clock,
        prompt.into(),
    )
    .map_err(core_error)?;
    let mut revoked = live.clone();
    revoked.local_context_authorized = false;
    assert!(matches!(
        run.finish(&mut next, &revoked, std::future::pending())
            .await
            .map_err(core_error)?,
        host::Outcome::AuthorizationLost
    ));
    // A revoked grant is not reused to settle already reaped resources.
    let stopped = recovery(dir.path())?;
    assert_eq!(stopped["terminal_intents"], 2);
    assert_eq!(stopped["unresolved"].as_array().map(Vec::len), Some(0));
    assert!(next.aggregate_local(&[handle]).is_err());
    assert_eq!(
        next.close().map_err(core_error)?.len(),
        0,
        "physical slot must be released"
    );
    assert!(next.seal_history(now(), &live).is_err());
    let abandoned = next.seal_after_close().map_err(core_error)?;
    ai_daemon::agent_catalog::record_history(dir.path(), &live.session.scope, &abandoned)?;
    let view = recovery(dir.path())?;
    assert_eq!(view["terminal_intents"], 2);
    assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(0));
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gateway_gguf_chains_two_reviewed_tasks_on_one_node() -> TestResult {
    use ai_agent_core::delegation::{
        State,
        orchestration::{self as o, Review, gateway as g},
    };
    use ai_daemon::{
        agent_catalog,
        inference_worker::{Files, Progress, gateway as host},
    };
    use ai_domain::EvidenceId;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};
    let read = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = read("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = read("RUSTOLLAMA_F15_GGUF")?;
    let rt = Sha256::digest(fs::read(&executable)?).into();
    let model = Sha256::digest(fs::read(&gguf)?).into();
    let files = Files::verify(&executable, rt, &gguf, model).map_err(core_error)?;
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let prompt = "hello";
    let snapshot = Sha256::digest(prompt.as_bytes()).into();
    let (mut gateway, live, first, initial) = gateway_launch(24, rt, model, snapshot)?;
    let clock = Instant::now()
        .checked_sub(Duration::from_millis(5))
        .ok_or_else(|| io::Error::other("clock"))?;
    let now = || clock.elapsed().as_millis() as u64;
    let submission = g::Submission {
        version: 1,
        request_id: "dependent".into(),
        snapshot,
        tasks: vec![g::TaskSpec {
            id: "followup".into(),
            agent: "reader".into(),
            goal: "Inspect the same approved text".into(),
            acceptance: "Review independently".into(),
            dependencies: vec![first.task.clone()],
            tools: vec![],
            isolated_write: false,
            tokens: 8,
            deadline_ms: 9_990,
            test_profile: None,
        }],
    };
    let approval = g::Admission {
        session: live.session.clone(),
        instance: gateway.instance(),
        submission: submission.fingerprint().map_err(core_error)?,
        evidence: EvidenceId::parse("approve-followup")?,
        expires_ms: 9_000,
        user_confirmed: true,
        low_risk_reviewed: false,
    };
    let followup = gateway
        .submit(now(), &live, submission, approval)
        .map_err(core_error)?
        .pop()
        .ok_or_else(|| io::Error::other("missing followup"))?;
    let plan = o::Constraints {
        choice: o::Choice::Manual(initial.candidate.id),
        allow_local_secondary: true,
        allow_principal: false,
        policy_revision: initial.reservation.policy_revision,
        quality_policy: initial.reservation.quality_policy,
        context_tokens: 1,
        max_observation_age_ms: 10_000,
    };
    let mut next = initial.reservation.clone();
    next.task = followup.task.clone();
    next.fence = [25; 32];
    next.evidence = EvidenceId::parse("followup-reservation")?;
    let run = host::start(
        &mut gateway,
        &live,
        &first,
        &initial,
        dir.path(),
        &files,
        clock,
        prompt.into(),
    )
    .map_err(core_error)?;
    assert!(gateway.capture_terminal_task(now(), &live, &first).is_err());
    assert!(
        run.subscribe_progress(&mut gateway, &live, &followup)
            .is_err()
    );
    let mut progress = run
        .subscribe_progress(&mut gateway, &live, &first)
        .map_err(core_error)?;
    assert_eq!(progress.current(), Progress::Started);
    let watch = async {
        let mut observations = Vec::new();
        while let Some(state) = progress.changed().await {
            observations.push(state);
        }
        observations
    };
    let (result, observed) = tokio::join!(
        run.finish(&mut gateway, &live, std::future::pending()),
        watch
    );
    assert!(observed.iter().any(|state| matches!(
        state,
        Progress::Generating {
            prompt_tokens: 5,
            sampled_tokens: 1..=3
        }
    )));
    assert_eq!(
        observed.last(),
        Some(&Progress::AwaitingReview {
            prompt_tokens: 5,
            completion_tokens: 3
        })
    );
    let host::Outcome::AwaitingReview(first_output) = result.map_err(core_error)? else {
        return Err(io::Error::other("first task did not produce output").into());
    };
    assert_eq!(
        gateway
            .status(now(), &live, &followup)
            .map_err(core_error)?
            .state,
        State::Queued
    );
    assert!(gateway.capture_terminal_task(now(), &live, &first).is_err());
    assert!(
        first_output
            .checkpoint_reviewed(&mut gateway, now(), &live)
            .is_err()
    );

    assert!(
        gateway
            .start(
                now(),
                &live,
                &followup,
                &[initial.candidate.clone()],
                plan,
                next.clone(),
                true
            )
            .is_err()
    );
    gateway
        .review_result(
            now(),
            &live,
            Review {
                task: first.task.clone(),
                result_evidence: first_output.result_evidence().clone(),
                snapshot,
                evidence: EvidenceId::parse("review-first")?,
                accepted: true,
            },
            true,
        )
        .map_err(core_error)?;

    let dispatch = gateway
        .start(
            now(),
            &live,
            &followup,
            &[initial.candidate.clone()],
            plan,
            next,
            true,
        )
        .map_err(core_error)?;
    assert!(
        host::start(
            &mut gateway,
            &live,
            &followup,
            &dispatch,
            dir.path(),
            &files,
            clock,
            prompt.into()
        )
        .is_err()
    );
    assert_eq!(
        recovery(dir.path())?["unresolved"].as_array().map(Vec::len),
        Some(1)
    );
    assert!(
        gateway.seal_history(now(), &live).is_err(),
        "dependent dispatch still holds its slot"
    );
    first_output
        .checkpoint_reviewed(&mut gateway, now(), &live)
        .map_err(core_error)?;
    first_output
        .checkpoint_reviewed(&mut gateway, now(), &live)
        .map_err(core_error)?;
    assert_eq!(recovery(dir.path())?["terminal_intents"], 1);
    let key_index = catalog_status(dir.path(), &[])?;
    let key = key_index["runs"][0]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    assert_eq!(key_index["runs"][0]["fully_archived"], false);
    let task_status = catalog_status(dir.path(), &["--run", key])?;
    assert_eq!(task_status["run"]["tasks"][0]["source"], "task_receipt");
    assert_eq!(task_status["run"]["tasks"][0]["reported_tokens"], 8);
    assert!(
        task_status["run"]["tasks"][0]
            .get("result_evidence")
            .is_none()
    );
    assert!(task_status["run"]["tasks"][0].get("artifact").is_none());

    // Check that an altered receipt is rejected instead of releasing the node.
    let journal = dir.path().join("dispatch-intents.v1.json");
    let exact = fs::read(&journal)?;
    let mut corrupted: Value = serde_json::from_slice(&exact)?;
    corrupted["closed"][0]["tasks"][0]["intent_fingerprint"] = serde_json::to_value([0u8; 32])?;
    fs::write(&journal, serde_json::to_vec(&corrupted)?)?;
    assert!(
        host::start(
            &mut gateway,
            &live,
            &followup,
            &dispatch,
            dir.path(),
            &files,
            clock,
            prompt.into()
        )
        .is_err()
    );
    fs::write(&journal, exact)?;

    let run = host::start(
        &mut gateway,
        &live,
        &followup,
        &dispatch,
        dir.path(),
        &files,
        clock,
        prompt.into(),
    )
    .map_err(core_error)?;
    let host::Outcome::AwaitingReview(second) = run
        .finish(&mut gateway, &live, std::future::pending())
        .await
        .map_err(core_error)?
    else {
        return Err(io::Error::other("dependent task did not produce output").into());
    };
    assert_eq!(second.for_local_review().text, "aaa");
    assert_ne!(second.result_evidence(), first_output.result_evidence());
    gateway
        .review_result(
            now(),
            &live,
            Review {
                task: followup.task.clone(),
                result_evidence: second.result_evidence().clone(),
                snapshot,
                evidence: EvidenceId::parse("review-second")?,
                accepted: true,
            },
            true,
        )
        .map_err(core_error)?;
    second
        .checkpoint_reviewed(&mut gateway, now(), &live)
        .map_err(core_error)?;
    let aggregate = gateway
        .aggregate_local(&[first, followup])
        .map_err(core_error)?;
    assert_eq!(aggregate.confirmed_tokens, 16);
    assert_eq!(aggregate.results.len(), 2);
    let sealed = gateway.seal_history(now(), &live).map_err(core_error)?;
    let original = fs::read(&journal)?;
    let mut conflicting: Value = serde_json::from_slice(&original)?;
    conflicting["closed"][0]["tasks"][0]["reported_tokens"] = serde_json::json!(7);
    fs::write(&journal, serde_json::to_vec(&conflicting)?)?;
    assert!(matches!(
        agent_catalog::record_history(dir.path(), &live.session.scope, &sealed),
        Err(agent_catalog::Error::IntentConflict)
    ));
    fs::write(&journal, original)?;
    agent_catalog::record_history(dir.path(), &live.session.scope, &sealed)?;
    assert_eq!(recovery(dir.path())?["terminal_intents"], 2);
    let task_status = catalog_status(dir.path(), &["--run", key])?;
    assert_eq!(task_status["run"]["fully_archived"], true);
    assert_eq!(task_status["run"]["recorded_tasks"], 2);
    assert_eq!(task_status["run"]["terminal_tasks"], 2);
    for task in task_status["run"]["tasks"]
        .as_array()
        .ok_or_else(|| io::Error::other("no tasks"))?
    {
        assert_eq!(task["source"], "archive");
        assert_eq!(task["reported_tokens"], 8);
        assert!(task.get("result_evidence").is_none());
        assert!(task.get("artifact").is_none());
    }

    Ok(())
}

type CrashGgufFixture = (ai_daemon::inference_worker::Files, [u8; 32], [u8; 32]);

fn crash_gguf_files() -> Result<CrashGgufFixture, Box<dyn Error>> {
    use ai_daemon::inference_worker::Files;
    use sha2::{Digest, Sha256};
    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let exe = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let model = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let exe_hash = Sha256::digest(fs::read(&exe)?).into();
    let model_hash = Sha256::digest(fs::read(&model)?).into();
    let files = Files::verify(&exe, exe_hash, &model, model_hash).map_err(core_error)?;
    Ok((files, exe_hash, model_hash))
}

#[tokio::test]
async fn crash_before_prompt_gguf_supervisor_fixture() -> TestResult {
    use ai_daemon::inference_worker::gateway as worker;
    use sha2::{Digest, Sha256};
    let Some(dir) = std::env::var_os("RUSTOLLAMA_F15_TEST_GGUF_CRASH_DIR") else {
        return Ok(());
    };
    let (files, runtime, model) = crash_gguf_files()?;
    let (mut gateway, live, handle, dispatch) =
        gateway_launch(51, runtime, model, Sha256::digest(b"hello").into())?;
    let _worker = worker::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        Path::new(&dir),
        &files,
        std::time::Instant::now() - std::time::Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    println!("F15::launch persisted");
    io::stdout().flush()?;
    // The pinned bridge waits for a prompt. Stop on EOF if the test parent
    // fails before sending SIGKILL, so a failed assertion won't leak it.
    let mut buffer = String::new();
    io::stdin().read_line(&mut buffer)?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gguf_crash_recovers_capacity_without_replaying_or_publishing() -> TestResult {
    use ai_daemon::{agent_catalog::Error as JournalError, inference_worker::gateway as worker};
    use sha2::{Digest, Sha256};
    use std::{
        os::unix::process::ExitStatusExt,
        time::{Duration, Instant},
    };

    let tmp = directory()?;
    let dir = tmp.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    let mut supervisor = tokio::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "crash_before_prompt_gguf_supervisor_fixture",
            "--nocapture",
        ])
        .env("RUSTOLLAMA_F15_TEST_GGUF_CRASH_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = supervisor
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout"))?;
    let mut reader = tokio::io::BufReader::new(stdout);
    use tokio::io::AsyncBufReadExt;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(8), async {
        while reader.read_line(&mut line).await? > 0 {
            if line.trim() == "F15::launch persisted" {
                return Ok::<_, io::Error>(());
            }
            line.clear();
        }
        Err(io::Error::other("supervisor exited before checkpoint"))
    })
    .await??;
    // Keep supervisor stdin open through kill (EOF also shuts it down).
    let supervisor_input = supervisor.stdin.take();
    assert_eq!(
        recovery(dir)?["local_processes"][0]["state"],
        "supervisor_present"
    );
    assert!(recovery(dir)?["local_processes"][0]["reboot_challenge"].is_null());
    let confirmation = "--confirm-previous-host-stopped";
    let incorrect = "f".repeat(64);
    assert!(
        !result(
            dir,
            "reconcile-reboot",
            "owner",
            &[&incorrect, confirmation],
            None
        )?
        .status
        .success()
    );
    let journal = dir.join("dispatch-intents.v1.json");
    let clean = fs::read(&journal)?;
    let raw: Value = serde_json::from_slice(&clean)?;
    let pid = raw["launches"][0]["process"]["worker"]["pid"]
        .as_u64()
        .ok_or_else(|| io::Error::other("worker identity missing"))?;
    assert_eq!(
        fs::read_link(format!("/proc/{pid}/exe"))?,
        Path::new(
            &std::env::var_os("RUSTOLLAMA_F15_LLAMA_BRIDGE")
                .ok_or_else(|| io::Error::other("missing bridge"))?
        )
    );
    let (files, runtime, model) = crash_gguf_files()?;
    let snapshot = Sha256::digest(b"hello").into();
    let (mut next, live, handle, dispatch) = gateway_launch(52, runtime, model, snapshot)?;
    let next_capture = next
        .checkpoint_dispatch(2, &live, &dispatch)
        .map_err(core_error)?;
    let scope = &dispatch.reservation.scope;
    assert!(matches!(
        ai_daemon::agent_catalog::record_dispatch_intent(dir, scope, &next_capture),
        Err(JournalError::IntentConflict)
    ));

    supervisor.kill().await?;
    assert_eq!(supervisor.wait().await?.signal(), Some(9));
    drop(supervisor_input);
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let view = recovery(dir)?;
            if view["local_processes"][0]["state"] == "exited_without_result" {
                assert_eq!(view["terminal_intents"], 0);
                assert_eq!(view["replay_allowed"], false);
                assert_eq!(view["unresolved"].as_array().map(Vec::len), Some(1));
                return Ok::<_, Box<dyn Error>>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;

    let mut wrong_boot = raw.clone();
    wrong_boot["launches"][0]["process"]["kernel"]["boot"] =
        serde_json::json!("00000000-0000-4000-8000-000000000001");
    fs::write(&journal, serde_json::to_vec(&wrong_boot)?)?;
    assert_eq!(recovery(dir)?["local_processes"][0]["state"], "unverified");
    assert!(matches!(
        ai_daemon::agent_catalog::record_dispatch_intent(dir, scope, &next_capture),
        Err(JournalError::IntentConflict)
    ));
    // Controlled fixture: the real child is already gone. Model a previous
    // kernel boot in its saved identity without rebooting the test machine.
    let view = recovery(dir)?;
    let challenge = view["local_processes"][0]["reboot_challenge"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing reboot challenge"))?;
    let before = fs::read(&journal)?;
    let mut switched = wrong_boot;
    switched["launches"][0]["process"]["kernel"]["boot"] =
        serde_json::json!("00000000-0000-4000-8000-000000000002");
    let switched = serde_json::to_vec(&switched)?;
    fs::write(&journal, &switched)?;
    assert!(
        !result(
            dir,
            "reconcile-reboot",
            "owner",
            &[challenge, confirmation],
            None
        )?
        .status
        .success()
    );
    assert_eq!(fs::read(&journal)?, switched);
    fs::write(&journal, &before)?;
    for (owner, args) in [
        ("other", vec![challenge, confirmation]),
        ("owner", vec![challenge]),
        ("owner", vec![incorrect.as_str(), confirmation]),
    ] {
        assert!(
            !result(dir, "reconcile-reboot", owner, &args, None)?
                .status
                .success()
        );
        assert_eq!(fs::read(&journal)?, before);
    }
    let confirm = || {
        result(
            dir,
            "reconcile-reboot",
            "owner",
            &[challenge, confirmation],
            None,
        )
    };
    assert_eq!(good(confirm()?)?.trim(), "operator_attested_exit");
    let attested = fs::read(&journal)?;
    assert_eq!(good(confirm()?)?.trim(), "operator_attested_exit");
    assert_eq!(fs::read(&journal)?, attested);
    let idx = catalog_status(dir, &[])?;
    let key = idx["runs"][0]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let projection = catalog_status(dir, &["--run", key])?;
    assert_eq!(
        projection["run"]["tasks"][0]["process"],
        "operator_attested_exit"
    );
    assert!(projection["run"]["tasks"][0]["outcome"].is_null());
    assert!(!projection.to_string().contains("reboot_challenge"));
    let status = recovery(dir)?;
    assert_eq!(
        status["local_processes"][0]["state"],
        "operator_attested_exit"
    );
    assert!(status["local_processes"][0]["reboot_challenge"].is_null());
    assert_eq!(status["terminal_intents"], 0);
    assert_eq!(status["replay_allowed"], false);
    assert_eq!(status["unresolved"].as_array().map(Vec::len), Some(1));

    let mut bad_receipt: Value = serde_json::from_slice(&attested)?;
    bad_receipt["reboot_receipts"][0]["challenge"] = serde_json::json!(incorrect);
    fs::write(&journal, serde_json::to_vec(&bad_receipt)?)?;
    assert!(
        !result(dir, "recovery", "owner", &[], None)?
            .status
            .success()
    );

    let mut wrong_intent: Value = serde_json::from_slice(&attested)?;
    wrong_intent["launches"][0]["intent"]["fingerprint"][0] = serde_json::json!(
        u8::try_from(
            wrong_intent["launches"][0]["intent"]["fingerprint"][0]
                .as_u64()
                .ok_or_else(|| io::Error::other("missing fingerprint"))?
        )? ^ 1
    );
    fs::write(&journal, serde_json::to_vec(&wrong_intent)?)?;
    assert!(
        !result(dir, "recovery", "owner", &[], None)?
            .status
            .success()
    );
    fs::write(&journal, attested)?;

    let (mut old, old_live, _, old_dispatch) = gateway_launch(51, runtime, model, snapshot)?;
    let replay = old
        .checkpoint_dispatch(2, &old_live, &old_dispatch)
        .map_err(core_error)?;
    assert!(matches!(
        ai_daemon::agent_catalog::record_dispatch_intent(dir, scope, &replay),
        Err(JournalError::IntentConflict)
    ));
    let running = worker::start(
        &mut next,
        &live,
        &handle,
        &dispatch,
        dir,
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    assert!(matches!(
        running
            .finish(&mut next, &live, std::future::pending())
            .await
            .map_err(core_error)?,
        worker::Outcome::AwaitingReview(_)
    ));
    assert_eq!(
        serde_json::from_str::<Value>(&good(result(dir, "history", "owner", &[], None)?)?)?["runs"],
        serde_json::json!([])
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gateway_gguf_cancels_during_sampled_progress_without_leaking_usage() -> TestResult {
    use ai_daemon::{
        agent_catalog,
        inference_worker::{Progress, gateway as host},
    };
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let (mut gateway, live, handle, dispatch) =
        gateway_launch(53, runtime, model, Sha256::digest(b"hello").into())?;
    let clock = Instant::now() - Duration::from_millis(5);
    let active = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        clock,
        "hello".into(),
    )
    .map_err(core_error)?;
    let mut sampling = active
        .subscribe_progress(&mut gateway, &live, &handle)
        .map_err(core_error)?;
    let final_state = active
        .subscribe_progress(&mut gateway, &live, &handle)
        .map_err(core_error)?;
    let saw_sampling = std::cell::Cell::new(false);
    let outcome = active
        .finish(&mut gateway, &live, async {
            while let Some(state) = sampling.changed().await {
                if matches!(
                    state,
                    Progress::Generating {
                        prompt_tokens: 5,
                        sampled_tokens: 1..=3
                    }
                ) {
                    saw_sampling.set(true);
                    return;
                }
            }
            std::future::pending().await
        })
        .await
        .map_err(core_error)?;
    assert!(saw_sampling.get());
    assert!(matches!(outcome, host::Outcome::Cancelled));
    assert_eq!(final_state.current(), Progress::Cancelled);
    assert!(!serde_json::to_string(&final_state.current())?.contains("tokens"));
    let index = catalog_status(dir.path(), &[])?;
    let key = index["runs"][0]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let selector = ["--run", key, "--task", "task"];
    let receipt = catalog_status(dir.path(), &selector)?;
    assert_eq!(receipt["task"]["source"], "task_receipt");
    assert_eq!(receipt["task"]["outcome"], "cancelled");
    assert!(receipt["task"]["reported_tokens"].is_null());
    assert!(receipt["task"]["resources"].is_null());
    assert!(receipt["task"].get("result_evidence").is_none());

    let sealed = gateway
        .seal_history(clock.elapsed().as_millis() as u64, &live)
        .map_err(core_error)?;
    agent_catalog::record_history(dir.path(), &live.session.scope, &sealed)?;
    let archived = catalog_status(dir.path(), &selector)?;
    assert_eq!(archived["task"]["source"], "archive");
    assert_eq!(archived["task"]["outcome"], "cancelled");
    assert!(archived["task"]["reported_tokens"].is_null());
    Ok(())
}

async fn pause_fixture_worker(launches: &[u8]) -> Result<rustix::process::Pid, Box<dyn Error>> {
    use rustix::process::{Pid, Signal, kill_process};
    use std::time::Duration;

    let journal: Value = serde_json::from_slice(launches)?;
    let raw = journal["launches"][0]["process"]["worker"]["pid"]
        .as_i64()
        .ok_or_else(|| io::Error::other("missing child PID"))?;
    let pid =
        Pid::from_raw(i32::try_from(raw)?).ok_or_else(|| io::Error::other("invalid child PID"))?;
    assert!(raw > 0);
    // The pinned worker cannot exit while it waits for its first prompt.
    // Pausing it avoids racing the tiny model in these lifecycle tests.
    kill_process(pid, Signal::STOP)?;
    tokio::time::timeout(Duration::from_secs(2), async {
        let path = format!("/proc/{raw}/status");
        loop {
            let status = fs::read_to_string(&path)?;
            if status.lines().any(|line| line.starts_with("State:\tT")) {
                return Ok::<(), io::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await??;

    Ok(pid)
}

#[tokio::test]
#[ignore = "requires ai-cli, pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn native_client_renders_gguf_progress_without_prompt_or_result() -> TestResult {
    use ai_agent_core::delegation::orchestration::Review;
    use ai_daemon::{agent_catalog, inference_worker::gateway as host};
    use ai_domain::EvidenceId;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let instance = bound_status_instance()?;
    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let (mut gateway, live, handle, dispatch) =
        gateway_launch(54, runtime, model, Sha256::digest(b"hello").into())?;
    let clock = Instant::now() - Duration::from_millis(5);
    let active = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        clock,
        "hello".into(),
    )
    .map_err(core_error)?;
    let progress = active
        .subscribe_correlated(&mut gateway, &live, &handle)
        .map_err(core_error)?;
    let native_cli = std::env::var_os("RUSTOLLAMA_F15_NATIVE_CLI")
        .ok_or_else(|| io::Error::other("missing native CLI"))?;
    let mut observer = tokio::process::Command::new(native_cli)
        .args(["lab-watch-delegation", "--correlate"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let pipe = observer
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no inherited pipe"))?;

    let (outcome, relayed) = tokio::join!(
        active.finish(&mut gateway, &live, std::future::pending()),
        progress.relay_to_native(pipe)
    );
    relayed?;
    let text = good(observer.wait_with_output().await?)?;
    assert!(text.contains("Generating:"));
    assert!(text.ends_with("Awaiting review: 3 sampled, 5 prompt tokens\n"));
    assert!(!text.contains("hello") && !text.contains("aaa") && !text.contains("evidence"));
    let host::Outcome::AwaitingReview(output) = outcome.map_err(core_error)? else {
        return Err(io::Error::other("no local result to review").into());
    };
    let run_key = text
        .lines()
        .find_map(|line| line.strip_prefix("Run key: "))
        .ok_or_else(|| io::Error::other("native client did not receive a run key"))?;
    let task_id = text
        .lines()
        .find_map(|line| line.strip_prefix("Task: "))
        .ok_or_else(|| io::Error::other("native client did not receive a task id"))?;
    let selector = ["--run", run_key, "--task", task_id];
    let detail = owner_status_json(instance.path(), dir.path(), &selector)?;
    assert_eq!(detail, catalog_status(dir.path(), &selector)?);
    let intent = owner_status_json(instance.path(), dir.path(), &["--agent", "reader"])?;
    assert_eq!(intent["tasks"][0]["source"], "dispatch_intent");
    assert!(intent["tasks"][0]["reported_tokens"].is_null());
    assert!(
        !owner_status(instance.path(), "other", dir.path(), &selector)?
            .status
            .success()
    );
    assert_eq!(detail["view"], "task");
    assert_eq!(detail["task"]["source"], "dispatch_intent");
    assert!(detail["task"]["outcome"].is_null());
    assert!(detail["task"]["resources"].is_null());
    assert!(
        !result(dir.path(), "status", "foreign", &selector, None)?
            .status
            .success()
    );
    assert!(
        catalog_status(dir.path(), &["--run", run_key, "--task", "sibling"])?["task"].is_null()
    );

    let now = || clock.elapsed().as_millis() as u64;
    gateway
        .review_result(
            now(),
            &live,
            Review {
                task: handle.task.clone(),
                result_evidence: output.result_evidence().clone(),
                snapshot: live.session.snapshot,
                evidence: EvidenceId::parse("native-client-review")?,
                accepted: true,
            },
            true,
        )
        .map_err(core_error)?;
    output
        .checkpoint_reviewed(&mut gateway, now(), &live)
        .map_err(core_error)?;
    let reviewed = owner_status_json(instance.path(), dir.path(), &selector)?;
    let thread = owner_status_json(instance.path(), dir.path(), &["--agent", "reader"])?;
    assert_eq!(thread["tasks"][0]["run_key"], run_key);
    assert_eq!(thread["tasks"][0]["source"], "task_receipt");
    assert_eq!(thread["tasks"][0]["reported_tokens"], 8);
    assert_eq!(thread["usage"]["reported_tokens"], 8);
    assert_eq!(thread["usage"]["tasks_with_reported_tokens"], 1);
    assert_eq!(reviewed["task"]["source"], "task_receipt");
    assert_eq!(reviewed["task"]["reported_tokens"], 8);
    let sample = output
        .for_local_review()
        .resources
        .ok_or_else(|| io::Error::other("real bridge did not report kernel metrics"))?;
    assert!(sample.peak_rss_bytes >= 1024);
    assert!(sample.user_cpu_us + sample.system_cpu_us > 0);
    eprintln!(
        "F15 process accounting: user_cpu_us={} system_cpu_us={} peak_rss_bytes={}",
        sample.user_cpu_us, sample.system_cpu_us, sample.peak_rss_bytes,
    );
    assert_eq!(reviewed["task"]["resources"], serde_json::to_value(sample)?);
    assert_eq!(
        thread["tasks"][0]["resources"],
        reviewed["task"]["resources"]
    );
    assert_eq!(reviewed["task"]["outcome"], "accepted");
    let archive = gateway.seal_history(now(), &live).map_err(core_error)?;
    agent_catalog::record_history(dir.path(), &live.session.scope, &archive)?;
    let archived = owner_status_json(instance.path(), dir.path(), &selector)?;
    let thread = owner_status_json(instance.path(), dir.path(), &["--agent", "reader"])?;
    assert_eq!(thread["tasks"][0]["source"], "archive");
    assert_eq!(thread["usage"]["reported_tokens"], 8);
    assert_eq!(thread["usage"]["tasks_with_reported_tokens"], 1);
    assert!(thread["tasks"][0].get("result_evidence").is_none());
    assert_eq!(archived["task"]["source"], "archive");
    assert_eq!(archived["task"]["reported_tokens"], 8);
    assert_eq!(archived["task"]["resources"], reviewed["task"]["resources"]);
    assert_eq!(
        thread["tasks"][0]["resources"],
        archived["task"]["resources"]
    );
    assert!(archived["task"].get("result_evidence").is_none());
    // Another generation has the same visible run/task labels, but cannot
    // shadow the selector received by the original native client.
    let other_generation = capture(56, 10)?;
    agent_catalog::record_history(dir.path(), &live.session.scope, &other_generation)?;
    assert_eq!(catalog_status(dir.path(), &selector)?, archived);
    let other_key = ai_ipc::delegation::display_run_key(other_generation.history().key());
    assert_ne!(other_key, run_key);
    assert_eq!(
        catalog_status(dir.path(), &["--run", &other_key, "--task", task_id])?["task"]["outcome"],
        "cancelled"
    );

    // Broken progress pipe cannot drive the worker or publish a result.
    let (mut next, live, handle, dispatch) =
        gateway_launch(55, runtime, model, Sha256::digest(b"hello").into())?;
    let other = directory()?;
    good(result(other.path(), "init", "owner", &[], None)?)?;
    let active = host::start(
        &mut next,
        &live,
        &handle,
        &dispatch,
        other.path(),
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    let observer = active
        .subscribe_progress(&mut next, &live, &handle)
        .map_err(core_error)?;
    let (pipe, reader) = tokio::io::duplex(16);
    drop(reader);
    assert!(
        matches!(observer.relay_to_native(pipe).await, Err(error) if error.kind() == io::ErrorKind::BrokenPipe)
    );
    assert!(matches!(
        active
            .finish(&mut next, &live, std::future::pending())
            .await
            .map_err(core_error)?,
        host::Outcome::AwaitingReview(_)
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "requires ai-cli, pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn native_client_reattaches_to_the_same_live_worker() -> TestResult {
    use ai_daemon::inference_worker::gateway::{self as host, ViewError};
    use rustix::process::{Signal, kill_process};
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};
    use tokio::io::AsyncReadExt;

    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let snapshot = Sha256::digest(b"hello").into();
    let (mut gateway, live, handle, dispatch) = gateway_launch(57, runtime, model, snapshot)?;
    let (.., other, _) = gateway_launch(58, runtime, model, snapshot)?;
    let mut run = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    let views = run.enable_live_views().map_err(core_error)?;
    assert!(matches!(run.enable_live_views(), Err(ViewError::Busy)));

    let path = dir.path().join("dispatch-intents.v1.json");
    let before = fs::read(&path)?;
    let pid = pause_fixture_worker(&before).await?;

    let native_cli = std::env::var_os("RUSTOLLAMA_F15_NATIVE_CLI")
        .ok_or_else(|| io::Error::other("missing native CLI"))?;
    let observer = async {
        let mut foreign = live.session.clone();
        foreign.account = [99; 32];
        assert!(matches!(
            views.attach(&foreign, &handle).await,
            Err(ViewError::Denied)
        ));
        assert!(matches!(
            views.attach(&live.session, &other).await,
            Err(ViewError::Denied)
        ));
        let first = views
            .attach(&live.session, &handle)
            .await
            .map_err(core_error)?;
        let second_slot = views
            .attach(&live.session, &handle)
            .await
            .map_err(core_error)?;
        assert!(matches!(
            views.attach(&live.session, &handle).await,
            Err(ViewError::Busy)
        ));

        let (pipe, mut reader) = tokio::io::duplex(128);
        let (disconnect, closed) = tokio::sync::oneshot::channel();
        let relay = tokio::spawn(first.relay_to_native(pipe, async {
            let _ = closed.await;
        }));
        let mut key_and_frame = [0; 38 + 4 + ai_ipc::delegation::SIZE];
        reader.read_exact(&mut key_and_frame).await?;
        let key = ai_ipc::delegation::Correlation::read(&mut key_and_frame.as_slice())?;
        assert_eq!(key.task(), "task");
        drop(reader);
        disconnect
            .send(())
            .map_err(|_| io::Error::other("relay already shut down"))?;
        assert!(
            matches!(relay.await?, Err(error) if error.kind() == io::ErrorKind::ConnectionAborted)
        );

        let resumed = views
            .attach(&live.session, &handle)
            .await
            .map_err(core_error)?;
        let mut cli = tokio::process::Command::new(native_cli)
            .args(["lab-watch-delegation", "--correlate"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let pipe = cli
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no pipe"))?;
        kill_process(pid, Signal::CONT)?;
        drop(second_slot);
        resumed
            .relay_to_native(pipe, std::future::pending())
            .await?;
        let stdout = good(cli.wait_with_output().await?)?;
        let run_key = ai_ipc::delegation::display_run_key(key.run_key());
        assert!(stdout.starts_with(&format!("Run key: {run_key}\nTask: task\n")));
        assert!(stdout.ends_with("Awaiting review: 3 sampled, 5 prompt tokens\n"));
        assert!(!stdout.contains("hello") && !stdout.contains("aaa"));
        Ok::<(), Box<dyn Error>>(())
    };
    let (outcome, observed) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            run.finish(&mut gateway, &live, std::future::pending()),
            observer
        )
    })
    .await?;
    observed?;
    let host::Outcome::AwaitingReview(output) = outcome.map_err(core_error)? else {
        return Err(io::Error::other("missing local review result").into());
    };
    assert_eq!(output.for_local_review().text, "aaa");
    assert_eq!(
        fs::read(path)?,
        before,
        "reattach must not record a second launch"
    );
    assert!(matches!(
        views.attach(&live.session, &handle).await,
        Err(ViewError::Closed)
    ));

    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gateway_cancellation_beats_queued_live_view() -> TestResult {
    use ai_daemon::inference_worker::gateway::{self as host, ViewError};
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let snapshot = Sha256::digest(b"hello").into();
    let (mut gateway, live, handle, dispatch) = gateway_launch(59, runtime, model, snapshot)?;
    let mut run = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    let views = run.enable_live_views().map_err(core_error)?;
    let pending = views.attach(&live.session, &handle);
    tokio::pin!(pending);
    std::future::poll_fn(|context| {
        use std::{future::Future, task::Poll};
        assert!(pending.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    let (view, outcome) = tokio::join!(
        pending,
        run.finish(&mut gateway, &live, std::future::ready(()))
    );
    assert!(matches!(view, Err(ViewError::Closed)));
    assert!(matches!(
        outcome.map_err(core_error)?,
        host::Outcome::Cancelled
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn real_gateway_retries_only_the_stop_receipt_when_storage_is_busy() -> TestResult {
    use ai_daemon::{
        agent_catalog,
        inference_worker::{Progress, gateway as host},
    };
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let (mut gateway, live, handle, dispatch) =
        gateway_launch(60, runtime, model, Sha256::digest(b"hello").into())?;
    let mut run = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    let control = run.enable_cancellation().map_err(core_error)?;
    let monitor = run
        .subscribe_progress(&mut gateway, &live, &handle)
        .map_err(core_error)?;
    let journal = dir.path().join("dispatch-intents.v1.json");
    let before = fs::read(&journal)?;
    pause_fixture_worker(&before).await?;
    let lock = File::options()
        .read(true)
        .write(true)
        .open(dir.path().join("agent-catalog.lock"))?;
    FileExt::try_lock_exclusive(&lock)?;

    let (observed, result) = tokio::join!(
        control.request(&live.session, &handle, true),
        run.finish(&mut gateway, &live, std::future::pending())
    );
    assert_eq!(observed, host::CancelStatus::StoppedReceiptPending);
    let Err(host::Error::StopCheckpoint {
        error: agent_catalog::Error::Busy,
        pending,
    }) = result
    else {
        return Err(io::Error::other("no exact retry receipt on storage contention").into());
    };
    assert_eq!(pending.phase(), Progress::Cancelled);
    assert_eq!(monitor.current(), Progress::Cancelled);
    assert_eq!(fs::read(&journal)?, before);
    assert!(matches!(
        pending.checkpoint(),
        Err(agent_catalog::Error::Busy)
    ));

    FileExt::unlock(&lock)?;
    drop(lock);
    let index = catalog_status(dir.path(), &[])?;
    let key = index["runs"][0]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let selector = ["--run", key, "--task", "task"];
    assert_eq!(
        catalog_status(dir.path(), &selector)?["task"]["source"],
        "dispatch_intent"
    );

    pending.checkpoint()?;
    let saved = fs::read(&journal)?;
    pending.checkpoint()?;
    assert_eq!(fs::read(&journal)?, saved);
    let saved: Value = serde_json::from_slice(&saved)?;
    let original: Value = serde_json::from_slice(&before)?;
    assert_eq!(saved["launches"], original["launches"]);
    assert_eq!(saved["entries"], original["entries"]);
    let status = catalog_status(dir.path(), &selector)?;
    assert_eq!(status["task"]["source"], "task_receipt");
    assert_eq!(status["task"]["outcome"], "cancelled");
    assert!(status["task"]["reported_tokens"].is_null());
    Ok(())
}

#[tokio::test]
#[ignore = "requires ai-cli, pinned Linux libllama bridge and synthetic GGUF; see F15 ADR"]
async fn native_client_observes_only_a_confirmed_cancel_of_its_exact_worker() -> TestResult {
    use ai_daemon::inference_worker::gateway::{self as host, CancelStatus};
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let dir = directory()?;
    good(result(dir.path(), "init", "owner", &[], None)?)?;
    let (files, runtime, model) = crash_gguf_files()?;
    let snap = Sha256::digest(b"hello").into();
    let (mut gateway, live, handle, dispatch) = gateway_launch(61, runtime, model, snap)?;
    let (.., other, _) = gateway_launch(62, runtime, model, snap)?;
    let mut run = host::start(
        &mut gateway,
        &live,
        &handle,
        &dispatch,
        dir.path(),
        &files,
        Instant::now() - Duration::from_millis(5),
        "hello".into(),
    )
    .map_err(core_error)?;
    let control = run.enable_cancellation().map_err(core_error)?;
    assert!(matches!(run.enable_cancellation(), Err(CancelStatus::Busy)));
    let views = run.enable_live_views().map_err(core_error)?;
    let monitor = run
        .subscribe_correlated(&mut gateway, &live, &handle)
        .map_err(core_error)?;
    let journal = fs::read(dir.path().join("dispatch-intents.v1.json"))?;
    let pid = pause_fixture_worker(&journal).await?;

    assert_eq!(
        control.request(&live.session, &handle, false).await,
        CancelStatus::Denied
    );
    {
        let abandoned = control.request(&live.session, &handle, true);
        tokio::pin!(abandoned);
        std::future::poll_fn(|cx| {
            use std::{future::Future, task::Poll};
            assert!(abandoned.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert_eq!(
            control.request(&live.session, &handle, true).await,
            CancelStatus::Busy
        );
        // No supervisor poll yet: dropping the awaiting request withdraws it.
    }

    let executable = std::env::var_os("RUSTOLLAMA_F15_NATIVE_CLI")
        .ok_or_else(|| io::Error::other("missing native CLI"))?;
    let mut cli = tokio::process::Command::new(executable)
        .args(["lab-watch-delegation", "--correlate"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let pipe = cli
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no pipe"))?;

    let operator = async {
        // Attach after the abandoned command has been drained, proving the
        // earlier queue entry did not stop the worker or close its inbox.
        let view = views
            .attach(&live.session, &handle)
            .await
            .map_err(core_error)?;
        drop(view);
        let mut foreign = live.session.clone();
        foreign.account = [94; 32];
        assert_eq!(
            control.request(&foreign, &handle, true).await,
            CancelStatus::Denied
        );
        assert_eq!(
            control.request(&live.session, &other, true).await,
            CancelStatus::Denied
        );
        assert_eq!(
            control.request(&live.session, &handle, true).await,
            CancelStatus::Stopped
        );
        assert_eq!(
            control.request(&live.session, &handle, true).await,
            CancelStatus::TooLate
        );
        Ok::<(), io::Error>(())
    };
    let (outcome, operated, relayed) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            run.finish(&mut gateway, &live, std::future::pending()),
            operator,
            monitor.relay_to_native(pipe)
        )
    })
    .await?;
    operated?;
    relayed?;
    assert!(matches!(
        outcome.map_err(core_error)?,
        host::Outcome::Cancelled
    ));
    assert!(
        !Path::new("/proc")
            .join(pid.as_raw_nonzero().to_string())
            .exists(),
        "the exact test worker must be reaped before success"
    );
    let stdout = good(cli.wait_with_output().await?)?;
    assert!(stdout.ends_with("Cancelled\n"));
    assert!(!stdout.contains("hello") && !stdout.contains("aaa"));
    let key = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Run key: "))
        .ok_or_else(|| io::Error::other("CLI did not receive the exact run reference"))?;
    let status = catalog_status(dir.path(), &["--run", key, "--task", "task"])?;
    assert_eq!(status["task"]["source"], "task_receipt");
    assert_eq!(status["task"]["outcome"], "cancelled");
    assert!(status["task"]["reported_tokens"].is_null());
    Ok(())
}

#[test]
fn bound_conversation_can_create_change_and_remove_subagent_profiles() -> TestResult {
    let instance = directory()?;
    let profiles = directory()?;
    let binary = env!("CARGO_BIN_EXE_ai-daemon");
    let instance_command = |verb: &str, args: &[&str]| {
        Command::new(binary)
            .arg(verb)
            .arg(instance.path())
            .args(args)
            .output()
    };
    let change = |chat: &str, args: &[&str], body: Option<&str>| {
        let mut cmd = Command::new(binary);
        cmd.arg("subagents")
            .arg(instance.path())
            .arg(chat)
            .arg(profiles.path())
            .args(args)
            .stdin(if body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(body) = body {
            child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("no stdin"))?
                .write_all(body.as_bytes())?;
        }
        child.wait_with_output()
    };

    good(instance_command("init", &[])?)?;
    assert!(!change("chat", &["init"], None)?.status.success());
    assert_eq!(fs::read_dir(profiles.path())?.count(), 0);
    for (verb, args) in [
        ("bind-local-owner", vec!["owner"]),
        ("lab-create-workspace", vec!["workspace"]),
        ("lab-create-project", vec!["project", "workspace"]),
        ("lab-create-chat", vec!["chat"]),
        ("lab-create-chat", vec!["other"]),
    ] {
        good(instance_command(verb, &args)?)?;
    }
    assert!(!change("chat", &["init"], None)?.status.success());
    good(instance_command("lab-bind-project", &["chat", "project"])?)?;
    good(instance_command("lab-bind-project", &["other", "project"])?)?;
    let initialized: Value = serde_json::from_str(&good(change("chat", &["init"], None)?)?)?;
    assert_eq!(initialized["revision"], 0);
    assert!(!change("chat", &["init"], None)?.status.success());
    assert!(!change("other", &["list"], None)?.status.success());

    let saved: Value =
        serde_json::from_str(&good(change("chat", &["create", "0"], Some(PROFILE))?)?)?;
    assert_eq!(saved["revision"], 1);
    let list = || -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_str(&good(change(
            "chat",
            &["list"],
            None,
        )?)?)?)
    };
    assert_eq!(list()?["profiles"][0]["role"], "reviewer");
    assert!(
        !change("other", &["update", "1"], Some(EDIT))?
            .status
            .success()
    );
    assert!(
        !change("chat", &["update", "0"], Some(EDIT))?
            .status
            .success()
    );
    let unsafe_profile = EDIT.replace("search", "write");
    assert!(
        !change("chat", &["update", "1"], Some(&unsafe_profile))?
            .status
            .success()
    );
    assert_eq!(list()?["revision"], 1);

    good(change("chat", &["update", "1"], Some(EDIT))?)?;
    let edited = list()?;
    assert_eq!(edited["revision"], 2);
    assert_eq!(edited["profiles"][0], serde_json::from_str::<Value>(EDIT)?);
    let catalog_bytes = fs::read(profiles.path().join(DATA))?;
    assert!(!profiles.path().join("dispatch-intents.v1.json").exists());
    assert!(!profiles.path().join("delegation-history.v1.json").exists());
    assert!(
        !change("chat", &["remove", "2", "reader"], None)?
            .status
            .success()
    );
    assert_eq!(fs::read(profiles.path().join(DATA))?, catalog_bytes);
    good(change(
        "chat",
        &["remove", "2", "reader", "--confirm"],
        None,
    )?)?;
    assert_eq!(list()?, serde_json::json!({"revision":3,"profiles":[]}));

    good(instance_command("lab-delete-chat", &["chat", "--confirm"])?)?;
    assert!(!change("chat", &["list"], None)?.status.success());
    assert!(
        !change("chat", &["create", "3"], Some(PROFILE))?
            .status
            .success()
    );
    assert!(!change("other", &["list"], None)?.status.success());
    assert!(!profiles.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[test]
fn bound_agent_history_pages_within_one_run_without_a_current_profile() -> TestResult {
    use ai_agent_core::delegation::{
        Access, Agent, Delegation, Limits, Model, Role, Task, orchestration::Coordinator,
    };
    use ai_daemon::agent_catalog::record_history;
    use ai_domain::RunId;
    use std::collections::BTreeSet;

    let instance = bound_status_instance()?;
    let dir = directory()?;
    let catalog = dir.path();
    good(result(catalog, "init", "owner", &[], None)?)?;
    let scope = host_scope()?;
    let run = RunId::parse("many-tasks")?;
    let dag = Delegation::new(
        scope.clone(),
        run.clone(),
        Limits {
            tasks: 40,
            parallel: 2,
            tokens: 100,
            deadline_ms: 100,
            result_bytes: 256,
        },
        BTreeSet::new(),
        Access::ReadOnly,
        ["reader", "other"]
            .into_iter()
            .map(|id| Agent {
                id: id.into(),
                role: Role::Reviewer,
                model: Model::Local {
                    model: "fixture".into(),
                },
                tools: BTreeSet::new(),
                access: Access::ReadOnly,
            })
            .collect(),
    )
    .map_err(core_error)?;
    let mut coordinator = Coordinator::new(dag, [63; 32]).map_err(core_error)?;
    // The test represents reviewed history, not live provider tasks.
    for i in 0..35 {
        coordinator
            .submit_batch(
                &scope,
                &run,
                vec![Task {
                    id: format!("task_{i:02}"),
                    agent: if i == 16 { "other" } else { "reader" }.into(),
                    goal: "private task text".into(),
                    acceptance: "private criteria".into(),
                    snapshot: [7; 32],
                    dependencies: vec![],
                    tools: BTreeSet::new(),
                    access: Access::ReadOnly,
                    tokens: 1,
                    deadline_ms: 80,
                }],
            )
            .map_err(core_error)?;
    }
    coordinator.cancel_all(&scope, &run).map_err(core_error)?;
    let archive = coordinator.seal_history(&scope, &run).map_err(core_error)?;
    record_history(catalog, &scope, &archive)?;
    let before = fs::read(catalog.join("delegation-history.v1.json"))?;

    let first = owner_status_json(instance.path(), catalog, &["--agent", "reader"])?;
    let key = first["next_after"]["run_key"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run cursor"))?;
    let task = first["next_after"]["task"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing task cursor"))?;
    let second = owner_status_json(
        instance.path(),
        catalog,
        &["--agent", "reader", "--after", key, task],
    )?;
    assert_eq!(first["view"], "agent");
    assert_eq!(first["tasks"].as_array().map(Vec::len), Some(32));
    assert_eq!(first["tasks"][31]["task"], "task_32");
    assert_eq!(second["tasks"].as_array().map(Vec::len), Some(2));
    assert_eq!(second["tasks"][0]["task"], "task_33");
    assert_eq!(second["tasks"][1]["task"], "task_34");
    assert!(second["next_after"].is_null());
    assert_eq!(first["usage"], second["usage"]);
    assert_eq!(first["usage"]["tasks_without_reported_tokens"], 34);
    assert_eq!(first["usage"]["tasks_with_reported_tokens"], 0);
    assert!(first["usage"]["reported_tokens"].is_null());
    assert_eq!(
        owner_status_json(instance.path(), catalog, &["--agent", "other"])?["tasks"][0]["task"],
        "task_16",
    );
    let all: BTreeSet<_> = [&first, &second]
        .into_iter()
        .filter_map(|view| view["tasks"].as_array())
        .flatten()
        .filter_map(|row| row["task"].as_str())
        .collect();
    assert_eq!(all.len(), 34);
    assert!(!all.contains("task_16"));
    assert!(!first.to_string().contains("private task text"));
    assert!(
        !owner_status(
            instance.path(),
            "chat",
            catalog,
            &["--agent", "reader", "--after", key]
        )?
        .status
        .success()
    );
    assert!(
        !owner_status(instance.path(), "other", catalog, &["--agent", "reader"])?
            .status
            .success()
    );
    good(
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("lab-delete-chat")
            .arg(instance.path())
            .args(["chat", "--confirm"])
            .output()?,
    )?;
    assert!(
        !owner_status(instance.path(), "chat", catalog, &["--agent", "reader"])?
            .status
            .success()
    );
    assert_eq!(
        fs::read(catalog.join("delegation-history.v1.json"))?,
        before
    );
    Ok(())
}

struct ModelProfileFixture {
    instance: tempfile::TempDir,
    catalog: tempfile::TempDir,
    store: tempfile::TempDir,
}

impl ModelProfileFixture {
    fn new() -> Result<Self, Box<dyn Error>> {
        let out = Self {
            instance: directory()?,
            catalog: directory()?,
            store: directory()?,
        };
        for (verb, args) in [
            ("init", vec![]),
            ("bind-local-owner", vec!["owner"]),
            ("lab-create-workspace", vec!["workspace"]),
            ("lab-create-project", vec!["project", "workspace"]),
            ("lab-create-chat", vec!["chat"]),
            ("lab-create-chat", vec!["other"]),
            ("lab-bind-project", vec!["chat", "project"]),
            ("lab-bind-project", vec!["other", "project"]),
        ] {
            good(
                Command::new(daemon_exec())
                    .arg(verb)
                    .arg(out.instance.path())
                    .args(args)
                    .output()?,
            )?;
        }
        good(out.command("chat").arg("init").output()?)?;
        let mut child = out
            .command("chat")
            .args(["create", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing input"))?
            .write_all(EDIT.as_bytes())?;
        good(child.wait_with_output()?)?;
        Ok(out)
    }

    fn command(&self, chat: &str) -> Command {
        let mut cmd = Command::new(daemon_exec());
        cmd.arg("subagents")
            .arg(self.instance.path())
            .arg(chat)
            .arg(self.catalog.path());
        cmd
    }

    fn select(&self, chat: &str, rev: &str, id: &str) -> io::Result<Output> {
        self.command(chat)
            .args(["select-model", rev, "reader"])
            .arg(self.store.path())
            .arg(id)
            .output()
    }

    fn verify(&self, rev: &str) -> io::Result<Output> {
        self.command("chat")
            .args(["model", rev, "reader"])
            .arg(self.store.path())
            .output()
    }

    fn import(&self, path: &Path) -> ai_model_store::Result<ai_model_store::Imported> {
        use ai_model_store::{Limits, Store};
        Store::open(self.store.path())?.import(
            path,
            None,
            None,
            Limits {
                max_import_bytes: 256 * 1024,
                max_committed_blob_bytes: 512 * 1024,
                metadata_bytes: 64 * 1024,
            },
            |_| true,
        )
    }
}

#[test]
fn selects_a_verified_immutable_model_without_altering_other_profile_fields() -> TestResult {
    let lab = ModelProfileFixture::new()?;
    let fake_id = "a".repeat(64);
    assert!(!lab.select("chat", "1", &fake_id)?.status.success());
    assert_eq!(
        fs::read_dir(lab.store.path())?.count(),
        0,
        "selection must not initialize a store"
    );
    assert!(
        !lab.verify("1")?.status.success(),
        "a legacy name is not a pin"
    );

    let inputs = directory()?;
    let path = inputs.path().join("model.gguf");
    let mut minimal = b"GGUF".to_vec();
    minimal.extend_from_slice(&3_u32.to_le_bytes());
    minimal.extend_from_slice(&1_u64.to_le_bytes());
    minimal.extend_from_slice(&0_u64.to_le_bytes());
    minimal.push(42);
    fs::write(&path, &minimal)?;
    let first = lab.import(&path)?;
    minimal[24] = 43;
    fs::write(&path, &minimal)?;
    let second = lab.import(&path)?;
    assert!(
        !lab.select("other", "1", &first.manifest_sha256)?
            .status
            .success()
    );
    assert!(
        !lab.select("chat", "0", &first.manifest_sha256)?
            .status
            .success()
    );

    let fake_pin = format!(
        "gguf-v1:{}:{}",
        first.manifest_sha256, first.manifest.blob_sha256
    );
    let mut unverified = lab
        .command("chat")
        .args(["update", "1"])
        .stdin(Stdio::piped())
        .spawn()?;
    unverified
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing input"))?
        .write_all(EDIT.replace("new-fixture", &fake_pin).as_bytes())?;
    assert!(
        !unverified.wait()?.success(),
        "generic update cannot install a pin"
    );
    let saved: Value =
        serde_json::from_str(&good(lab.select("chat", "1", &first.manifest_sha256)?)?)?;
    assert_eq!(saved["revision"], 2);
    assert_eq!(saved["blob_sha256"], first.manifest.blob_sha256);
    assert_eq!(saved["runtime_validated"], false);
    assert_eq!(saved["bytes"], minimal.len());
    assert_eq!(
        good(lab.select("chat", "2", &first.manifest_sha256)?)?,
        good(lab.verify("2")?)?
    );
    assert!(
        !lab.select("chat", "1", &second.manifest_sha256)?
            .status
            .success()
    );

    let replaced: Value =
        serde_json::from_str(&good(lab.select("chat", "2", &second.manifest_sha256)?)?)?;
    assert_eq!(replaced["revision"], 3);
    assert_eq!(replaced["manifest_sha256"], second.manifest_sha256);
    let list: Value = serde_json::from_str(&good(lab.command("chat").arg("list").output()?)?)?;
    assert_eq!(list["revision"], 3);
    let expected_pin = format!(
        "gguf-v1:{}:{}",
        second.manifest_sha256, second.manifest.blob_sha256
    );
    let mut unchanged: Value = serde_json::from_str(EDIT)?;
    unchanged["local_model"] = Value::String(expected_pin);
    assert_eq!(list["profiles"][0], unchanged);
    let data = fs::read(lab.catalog.path().join(DATA))?;

    // Tamper without changing length; a selected record does not attest future integrity.
    fs::write(
        lab.store
            .path()
            .join("blobs")
            .join(second.manifest.blob_sha256),
        vec![0; minimal.len()],
    )?;
    assert!(!lab.verify("3")?.status.success());
    assert!(
        !lab.select("chat", "3", &second.manifest_sha256)?
            .status
            .success()
    );
    assert_eq!(fs::read(lab.catalog.path().join(DATA))?, data);
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[tokio::test]
#[ignore = "requires the pinned Linux llama.cpp bridge and a GGUF fixture; see F15 ADR"]
async fn real_worker_uses_the_model_pinned_in_the_saved_profile() -> TestResult {
    use ai_agent_core::delegation::{
        self as d,
        orchestration::{
            self as o,
            catalog::{ModelPin, RunConfig},
        },
    };
    use ai_daemon::inference_worker::{self as worker, Files, Outcome};
    use ai_domain::RunId;
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeSet, time::Instant};

    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let runtime = Sha256::digest(fs::read(&executable)?).into();
    let model_digest = Sha256::digest(fs::read(&gguf)?).into();
    let lab = ModelProfileFixture::new()?;
    let imported = lab.import(&gguf)?;
    good(lab.select("chat", "1", &imported.manifest_sha256)?)?;
    let scope = host_scope()?;
    let parent = RunId::parse("review-run")?;
    let view: Value = serde_json::from_str(&good(lab.command("chat").arg("list").output()?)?)?;
    let saved = view["profiles"][0]["local_model"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing profile model"))?;
    let selected_model = d::Model::Local {
        model: saved.into(),
    };
    let pin = ModelPin::parse(saved).ok_or_else(|| io::Error::other("missing pin"))?;
    assert_eq!(pin.blob_digest, model_digest);
    let cas_blob = lab.store.path().join("blobs").join(pin.blob_sha256);
    let spec = || RunConfig {
        parent: parent.clone(),
        epoch: [45; 32],
        limits: d::Limits {
            tasks: 1,
            parallel: 1,
            tokens: 8,
            deadline_ms: 10_000,
            result_bytes: 256,
        },
        parent_tools: BTreeSet::new(),
        agent_ids: vec!["reader".into()],
    };
    use ai_daemon::agent_catalog::profiles::open_saved_run;
    assert!(open_saved_run(lab.catalog.path(), &scope, 1, spec()).is_err());
    let mut coordinator = open_saved_run(lab.catalog.path(), &scope, 2, spec())?;
    let prompt = "hello";
    let snapshot = Sha256::digest(prompt.as_bytes()).into();
    coordinator
        .submit_batch(
            &scope,
            &parent,
            vec![d::Task {
                id: "task".into(),
                agent: "reader".into(),
                goal: "Summarize fixture".into(),
                acceptance: "Review the result".into(),
                snapshot,
                dependencies: vec![],
                tools: BTreeSet::new(),
                access: d::Access::ReadOnly,
                tokens: 8,
                deadline_ms: 9_990,
            }],
        )
        .map_err(core_error)?;

    let (_, fixture) = placed(
        45,
        45,
        snapshot,
        10_000,
        true,
        (worker::WORKER, runtime),
        model_digest,
        worker::configuration(),
        8,
    )?;
    let mut candidate = fixture.candidate;
    candidate.model = selected_model;
    let rules = o::Constraints {
        choice: o::Choice::RemoteFirst,
        allow_local_secondary: true,
        allow_principal: false,
        policy_revision: candidate.policy_revision,
        quality_policy: candidate.quality_policy,
        context_tokens: 1,
        max_observation_age_ms: 20,
    };
    let mut wrong = candidate.clone();
    wrong.model_digest = [6; 32];
    assert!(matches!(
        coordinator.start(
            &scope,
            &parent,
            "task",
            &[wrong],
            rules,
            fixture.reservation.clone(),
            true
        ),
        Err(o::Error::NoRoute)
    ));
    let dispatch = coordinator
        .start(
            &scope,
            &parent,
            "task",
            &[candidate],
            rules,
            fixture.reservation,
            true,
        )
        .map_err(core_error)?;
    let files =
        Files::verify(&executable, runtime, &cas_blob, pin.blob_digest).map_err(core_error)?;
    let running = worker::start(
        &mut coordinator,
        lab.catalog.path(),
        &files,
        &dispatch,
        Instant::now(),
        prompt.into(),
    )
    .map_err(core_error)?;
    let outcome = running
        .finish(&mut coordinator, std::future::pending())
        .await
        .map_err(core_error)?;
    let Outcome::AwaitingReview(generation) = outcome else {
        return Err(io::Error::other(format!("runtime did not generate: {outcome:?}")).into());
    };
    assert_eq!(
        (
            generation.prompt_tokens,
            generation.completion_tokens,
            generation.text.as_str()
        ),
        (5, 3, "aaa")
    );
    assert_eq!(
        coordinator
            .state(&scope, &parent, "task")
            .map_err(core_error)?,
        d::State::AwaitingReview
    );
    Ok(())
}

fn run_local_cli(
    lab: &ModelProfileFixture,
    chat: &str,
    revision: &str,
    bridge: &Path,
    bridge_digest: &str,
    confirmation: &str,
) -> Command {
    let mut command = lab.command(chat);
    command
        .args(["run-local", revision, "reader"])
        .arg(lab.store.path())
        .arg(bridge)
        .args([bridge_digest, "8", confirmation])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[test]
fn cli_local_run_denies_before_any_new_dispatch_if_scope_or_confirmation_is_missing() -> TestResult
{
    let lab = ModelProfileFixture::new()?;
    let executable = Path::new("/nonexistent-f15-bridge");
    let digest = "a".repeat(64);
    for (chat, rev, confirm) in [
        ("other", "1", "--confirm-isolated-cpu"),
        ("chat", "0", "--confirm-isolated-cpu"),
        ("chat", "1", "--not-confirmed"),
        ("chat", "1", "--confirm-isolated-cpu"), // unverified legacy model
    ] {
        let reply = run_local_cli(&lab, chat, rev, executable, &digest, confirm).output()?;
        assert!(!reply.status.success());
        assert!(reply.stdout.is_empty());
    }
    assert!(fs::read_dir(lab.store.path())?.next().is_none());
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_launches_pinned_gguf_and_archives_only_reviewed_metadata() -> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&executable)?));
    let lab = ModelProfileFixture::new()?;
    let model = lab.import(&gguf)?;
    good(lab.select("chat", "1", &model.manifest_sha256)?)?;

    // Wrong pin and overlong prompt must not create even a dispatch intent.
    let bad = run_local_cli(
        &lab,
        "chat",
        "2",
        &executable,
        &"1".repeat(64),
        "--confirm-isolated-cpu",
    )
    .output()?;
    assert!(!bad.status.success() && bad.stdout.is_empty());
    let tokio_command = |executable: &Path, hash: &str| {
        let command = run_local_cli(
            &lab,
            "chat",
            "2",
            executable,
            hash,
            "--confirm-isolated-cpu",
        );
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        command
    };
    let mut malformed = tokio_command(&executable, &hash).spawn()?;
    let mut input = malformed
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    input.write_all(&vec![b'a'; 4098]).await?;
    drop(input);
    let response =
        tokio::time::timeout(Duration::from_secs(8), malformed.wait_with_output()).await??;
    assert!(!response.status.success() && response.stdout.is_empty());
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());

    // Only the exact challenge accepts. A previous run's challenge and
    // EOF leave the current run rejected.
    let mut previous = String::new();
    for attempt in 0..3 {
        let accept = attempt == 0;
        let mut child = tokio_command(&executable, &hash).spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let mut output = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
        );
        input.write_all(b"hello\n").await?;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(10), output.read_line(&mut line)).await??;
        let review: Value = serde_json::from_str(&line)?;
        assert_eq!(review["status"], "awaiting_review");
        assert_eq!(review["generation"]["text"], "aaa");
        assert_eq!(review["generation"]["completion_tokens"], 3);
        let current = review["review"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing challenge"))?;
        assert_ne!(current, previous);
        if attempt != 2 {
            let supplied = if accept { current } else { previous.as_str() };
            input
                .write_all(format!("accept {supplied}\n").as_bytes())
                .await?;
        }
        previous = current.to_owned();
        drop(input);
        line.clear();
        tokio::time::timeout(Duration::from_secs(10), output.read_to_string(&mut line)).await??;
        good(child.wait_with_output().await?)?;
        let final_result: Value = serde_json::from_str(&line)?;
        let expected = if accept { "accepted" } else { "rejected" };
        assert_eq!(final_result["status"], expected);
        assert!(final_result.get("approved_result").is_none());
        let key = final_result["run"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing run key"))?;
        let status = good(
            lab.command("chat")
                .args(["status", "--run", key, "--task", "local-task"])
                .output()?,
        )?;
        let details: Value = serde_json::from_str(&status)?;
        assert_eq!(details["task"]["outcome"], expected);
        assert_eq!(details["task"]["reported_tokens"], 8);
        assert!(!status.contains("hello") && !status.contains("\"aaa\""));
    }

    // Stop a pinned fixture wrapper in its own PID to make cancellation
    // deterministic. Its argv is unchanged and it never opens other data.
    let shim = lab.instance.path().join("pause-test-bridge");
    fs::write(&shim, b"#!/bin/sh\nkill -STOP \"$$\"\nexit 1\n")?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700))?;
    let mut child =
        tokio_command(&shim, &format!("{:x}", Sha256::digest(fs::read(&shim)?))).spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    input.write_all(b"hello\n").await?;
    let pid = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let data = fs::read(lab.catalog.path().join("dispatch-intents.v1.json"))?;
            let journal: Value = serde_json::from_slice(&data)?;
            if let Some(launches) = journal["launches"].as_array() {
                if let Some(raw) = launches
                    .get(3)
                    .and_then(|v| v["process"]["worker"]["pid"].as_u64())
                {
                    return Ok::<u64, Box<dyn Error>>(raw);
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    let live_pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
        .ok_or_else(|| io::Error::other("missing supervisor PID"))?;
    rustix::process::kill_process(live_pid, rustix::process::Signal::TERM)?;
    drop(input);
    let response =
        good(tokio::time::timeout(Duration::from_secs(8), child.wait_with_output()).await??)?;
    let cancelled: Value = serde_json::from_str(&response)?;
    assert_eq!(cancelled["status"], "cancelled");
    assert!(!response.contains("generation"));
    assert!(!Path::new("/proc").join(pid.to_string()).exists());
    let key = cancelled["run"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let status: Value = serde_json::from_str(&good(
        lab.command("chat")
            .args(["status", "--run", key, "--task", "local-task"])
            .output()?,
    )?)?;
    assert_eq!(status["task"]["outcome"], "cancelled");
    assert!(status["task"]["reported_tokens"].is_null());
    Ok(())
}

impl ModelProfileFixture {
    fn append(&self, chat: &str, id: &str, role: &str, body: &str) -> TestResult {
        let mut child = Command::new(daemon_exec())
            .arg("lab-append-message")
            .arg(self.instance.path())
            .args([chat, id, role])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing input"))?
            .write_all(body.as_bytes())?;
        good(child.wait_with_output()?)?;
        Ok(())
    }

    fn context(&self, chat: &str, rev: &str, seqs: &[&str]) -> io::Result<Output> {
        self.command(chat)
            .args(["context-plan", rev, "reader"])
            .args(seqs)
            .output()
    }
}

#[test]
fn context_plan_is_scoped_exact_bounded_and_contains_no_history_bodies() -> TestResult {
    let lab = ModelProfileFixture::new()?;
    lab.append("chat", "one", "user", "selected")?;
    lab.append("chat", "two", "assistant", &"á".repeat(513))?;
    lab.append("chat", "three", "assistant", "included")?;
    lab.append("other", "one", "user", "selected")?;
    let denied = lab.context("chat", "1", &["1", "3"])?;
    assert!(!denied.status.success() && denied.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&denied.stderr)
            .contains("does not allow reading selected chat context")
    );
    good(lab.permissions("chat", "1", &["--confirm", "read"])?)?;
    let preview = good(lab.context("chat", "2", &["1", "3"])?)?;
    assert!(!preview.contains("included"));
    let dto: Value = serde_json::from_str(&preview)?;
    assert_eq!(
        dto["selected"],
        serde_json::json!([
            {"sequence":1,"role":"user","bytes":8},
            {"sequence":3,"role":"assistant","bytes":8},
        ])
    );
    assert_ne!(
        serde_json::from_str::<Value>(&good(lab.context("chat", "2", &["1"])?)?)?["context_sha256"],
        dto["context_sha256"],
    );
    for (chat, rev, seqs) in [
        ("other", "2", vec!["1"]),
        ("chat", "0", vec!["1"]),
        ("chat", "2", vec!["0"]),
        ("chat", "2", vec!["1", "1"]),
        ("chat", "2", vec!["3", "1"]),
        ("chat", "2", vec!["2"]),
        ("chat", "2", vec!["4"]),
    ] {
        let rejected = lab.context(chat, rev, &seqs)?;
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
    }
    assert_eq!(good(lab.context("chat", "2", &["1", "3"])?)?, preview);
    good(
        Command::new(daemon_exec())
            .arg("lab-delete-chat")
            .arg(lab.instance.path())
            .args(["chat", "--confirm"])
            .output()?,
    )?;
    assert!(!lab.context("chat", "2", &["1"])?.status.success());
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_passes_only_pinned_context_and_exports_only_after_explicit_review() -> TestResult
{
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let model = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let lab = ModelProfileFixture::new()?;
    let model = lab.import(&model)?;
    good(lab.select("chat", "1", &model.manifest_sha256)?)?;
    let binary_sha = format!("{:x}", Sha256::digest(fs::read(&executable)?));
    lab.append("chat", "a", "user", "alpha")?;
    lab.append("chat", "b", "assistant", "unselected-secret-fixture")?;
    lab.append("chat", "c", "assistant", "omega")?;
    assert!(!lab.context("chat", "2", &["1", "3"])?.status.success());
    good(lab.permissions("chat", "2", &["--confirm", "read", "search"])?)?;
    let plan: Value = serde_json::from_str(&good(lab.context("chat", "3", &["1", "3"])?)?)?;
    let context_sha = plan["context_sha256"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing context digest"))?;
    lab.append("chat", "d", "user", "a new unselected message")?;
    let command = |revision: &str, digest: &str, seqs: &[&str]| {
        let mut c = lab.command("chat");
        c.args(["run-local", revision, "reader"])
            .arg(lab.store.path())
            .arg(&executable)
            .args([
                &binary_sha,
                "256",
                "--confirm-isolated-cpu",
                "--with-context",
                digest,
            ])
            .args(seqs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    };
    let wrong = command("3", &"0".repeat(64), &["1", "3"]).output()?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    let wrong = command("3", context_sha, &["1", "2"]).output()?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());

    let mut child = tokio::process::Command::from(command("3", context_sha, &["1", "3"]))
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let mut output = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?,
    );
    input.write_all(b"hello\n").await?;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(12), output.read_line(&mut line)).await??;
    let preview: Value = serde_json::from_str(&line)?;
    assert_eq!(preview["status"], "awaiting_review");
    assert!(preview.get("approved_result").is_none());
    let review = preview["review"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing challenge"))?;
    input
        .write_all(format!("export {review}\n").as_bytes())
        .await?;
    drop(input);
    line.clear();
    tokio::time::timeout(Duration::from_secs(10), output.read_to_string(&mut line)).await??;
    good(child.wait_with_output().await?)?;
    let closed: Value = serde_json::from_str(&line)?;
    assert_eq!(closed["status"], "accepted");
    let payload = &closed["approved_result"];
    assert_eq!(payload["version"], 1);
    assert_eq!(payload["generation"], preview["generation"]);
    let exact = br#"{"version":1,"task":"hello","selected_context":[{"sequence":1,"role":"user","text":"alpha"},{"sequence":3,"role":"assistant","text":"omega"}]}"#;
    assert_eq!(
        payload["snapshot_sha256"],
        format!("{:x}", Sha256::digest(exact))
    );
    let generation = &payload["generation"];
    let artifact = format!(
        r#"{{"text":{},"prompt_tokens":{},"completion_tokens":{}}}"#,
        serde_json::to_string(&generation["text"])?,
        generation["prompt_tokens"],
        generation["completion_tokens"]
    );
    assert_eq!(
        payload["artifact_sha256"],
        format!("{:x}", Sha256::digest(artifact))
    );
    let key = closed["run"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let archived = good(
        lab.command("chat")
            .args(["status", "--run", key, "--task", "local-task"])
            .output()?,
    )?;
    assert_eq!(
        serde_json::from_str::<Value>(&archived)?["task"]["outcome"],
        "accepted"
    );
    assert!(
        !archived.contains("unselected-secret-fixture")
            && !archived.contains("alpha")
            && !archived.contains("omega")
    );
    assert!(!archived.contains("approved_result"));
    good(lab.permissions("chat", "3", &["--confirm", "none"])?)?;
    assert!(!lab.context("chat", "4", &["1", "3"])?.status.success());
    let before = fs::read(lab.catalog.path().join("dispatch-intents.v1.json"))?;
    let revoked = command("4", context_sha, &["1", "3"]).output()?;
    assert!(!revoked.status.success() && revoked.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&revoked.stderr)
            .contains("does not allow reading selected chat context")
    );
    assert!(
        !command("3", context_sha, &["1", "3"])
            .output()?
            .status
            .success()
    );
    assert_eq!(
        fs::read(lab.catalog.path().join("dispatch-intents.v1.json"))?,
        before
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_chain_waits_for_durable_review_and_launches_only_one_worker_at_a_time()
-> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&executable)?));

    for branch in ["accept", "reject", "busy-journal"] {
        let lab = ModelProfileFixture::new()?;
        let model = lab.import(&gguf)?;
        good(lab.select("chat", "1", &model.manifest_sha256)?)?;
        lab.pin_local_node("2")?;
        let journal_path = lab.catalog.path().join("dispatch-intents.v1.json");
        let index = || -> Result<Value, Box<dyn Error>> {
            Ok(serde_json::from_slice(&fs::read(&journal_path)?)?)
        };
        let mut command = lab.command("chat");
        command
            .args(["run-local-chain", "3", "reader"])
            .arg(lab.store.path())
            .arg(&executable)
            .args([&hash, "32", "--confirm-isolated-cpu"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // Both task instructions must be available before the first launch.
        let mut malformed = tokio::process::Command::from(lab.command("chat"));
        malformed
            .args(["run-local-chain", "3", "reader"])
            .arg(lab.store.path())
            .arg(&executable)
            .args([&hash, "32", "--confirm-isolated-cpu"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut malformed = malformed.kill_on_drop(true).spawn()?;
        let mut input = malformed
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        input.write_all(b"hello\n").await?;
        drop(input);
        let invalid =
            tokio::time::timeout(Duration::from_secs(8), malformed.wait_with_output()).await??;
        assert!(!invalid.status.success());
        assert!(!journal_path.exists());

        let mut child = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let mut out = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
        );
        input.write_all(b"hello\nbye\n").await?;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(10), out.read_line(&mut line)).await??;
        let first: Value = serde_json::from_str(&line)?;
        assert_eq!(first["task"], "local-task");
        assert_eq!(first["status"], "awaiting_review");
        let before = index()?;
        assert_eq!(before["entries"].as_array().map(Vec::len), Some(1));
        assert!(before.get("closed").is_none());
        let first_worker = before["launches"][0]["process"]["worker"]["pid"]
            .as_u64()
            .ok_or_else(|| io::Error::other("missing first worker PID"))?;
        assert!(!Path::new("/proc").join(first_worker.to_string()).exists());
        let challenge = first["review"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing challenge"))?;

        let hold = if branch == "busy-journal" {
            let f = File::options()
                .read(true)
                .write(true)
                .open(lab.catalog.path().join("agent-catalog.lock"))?;
            FileExt::try_lock_exclusive(&f)?;
            Some(f)
        } else {
            None
        };
        let choice = if branch == "reject" {
            "reject"
        } else {
            "accept"
        };
        input
            .write_all(format!("{choice} {challenge}\n").as_bytes())
            .await?;

        if branch == "accept" {
            line.clear();
            tokio::time::timeout(Duration::from_secs(10), out.read_line(&mut line)).await??;
            let second: Value = serde_json::from_str(&line)?;
            assert_eq!(second["task"], "local-followup");
            assert_eq!(second["status"], "awaiting_review");
            let during = index()?;
            assert_eq!(during["entries"].as_array().map(Vec::len), Some(2));
            assert_eq!(during["closed"].as_array().map(Vec::len), Some(1));
            assert_eq!(during["closed"][0]["tasks"][0]["outcome"], "accepted");
            assert_eq!(during["closed"][0]["tasks"][0]["task"], "local-task");
            let second_worker = during["launches"][1]["process"]["worker"]["pid"]
                .as_u64()
                .ok_or_else(|| io::Error::other("missing second worker PID"))?;
            assert_ne!(second_worker, first_worker);
            assert!(!Path::new("/proc").join(second_worker.to_string()).exists());
            let second_review = second["review"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing challenge"))?;
            assert_ne!(second_review, challenge);
            input
                .write_all(format!("export {second_review}\n").as_bytes())
                .await?;
        }
        drop(input);
        line.clear();
        tokio::time::timeout(Duration::from_secs(10), out.read_to_string(&mut line)).await??;
        let output = child.wait_with_output().await?;
        if branch == "busy-journal" {
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("catalog is busy"));
            assert!(line.is_empty());
            assert_eq!(index()?["entries"].as_array().map(Vec::len), Some(1));
            assert!(
                !lab.catalog
                    .path()
                    .join("delegation-history.v1.json")
                    .exists()
            );
            drop(hold);
            continue;
        }
        good(output)?;
        let terminal: Value = serde_json::from_str(&line)?;
        let expected = if branch == "accept" {
            "accepted"
        } else {
            "incomplete"
        };
        assert_eq!(terminal["status"], expected);
        assert!(terminal["tasks"][0].get("approved_result").is_none());
        if branch == "accept" {
            assert_eq!(
                terminal["tasks"][1]["approved_result"]["snapshot_sha256"],
                format!("{:x}", Sha256::digest(b"bye"))
            );
        } else {
            assert_eq!(index()?["entries"].as_array().map(Vec::len), Some(1));
            assert_eq!(terminal["tasks"][0]["status"], "rejected");
            assert_eq!(terminal["tasks"][1]["status"], "blocked");
        }
        let key = terminal["run"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing run key"))?;
        let view = good(
            lab.command("chat")
                .args(["status", "--run", key, "--task", "local-followup"])
                .output()?,
        )?;
        let row: Value = serde_json::from_str(&view)?;
        assert_eq!(
            row["task"]["outcome"],
            if branch == "accept" {
                "accepted"
            } else {
                "blocked"
            }
        );
        assert!(!view.contains("approved_result") && !view.contains("bye"));
    }
    Ok(())
}

impl ModelProfileFixture {
    fn permissions(&self, chat: &str, rev: &str, values: &[&str]) -> io::Result<Output> {
        let action = if values.is_empty() {
            "permissions"
        } else {
            "set-permissions"
        };
        self.command(chat)
            .args([action, rev, "reader"])
            .args(values)
            .output()
    }
}

#[test]
fn permissions_edit_only_one_profile_and_does_not_grant_worker_tools() -> TestResult {
    let lab = ModelProfileFixture::new()?;
    let mut add = lab
        .command("chat")
        .args(["create", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    add.stdin
        .take()
        .ok_or_else(|| io::Error::other("missing input"))?
        .write_all(PROFILE.replace("reader", "second").as_bytes())?;
    good(add.wait_with_output()?)?;
    let permissions = |rev: &str| -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_str(&good(lab.permissions(
            "chat",
            rev,
            &[],
        )?)?)?)
    };
    let list = || -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_str(&good(
            lab.command("chat").arg("list").output()?,
        )?)?)
    };
    let original = list()?;
    let props = permissions("2")?;
    assert_eq!(props["configured"], serde_json::json!(["search"]));
    assert_eq!(props["selected_context_read_configured"], false);
    assert_eq!(props["local_worker_tools"], serde_json::json!([]));
    let before = fs::read(lab.catalog.path().join(DATA))?;
    for (chat, rev, args) in [
        ("other", "2", vec!["--confirm", "read"]),
        ("chat", "1", vec!["--confirm", "read"]),
        ("chat", "2", vec!["read"]),
        ("chat", "2", vec!["--confirm", "read", "read"]),
        ("chat", "2", vec!["--confirm", "read", "replace"]),
        ("chat", "2", vec!["--confirm", "search", "none"]),
    ] {
        let denied = lab.permissions(chat, rev, &args)?;
        assert!(!denied.status.success() && denied.stdout.is_empty());
    }
    assert_eq!(before, fs::read(lab.catalog.path().join(DATA))?);
    let allowed: Value = serde_json::from_str(&good(lab.permissions(
        "chat",
        "2",
        &["--confirm", "read", "search"],
    )?)?)?;
    assert_eq!(allowed["revision"], 3);
    assert_eq!(allowed["configured"], serde_json::json!(["read", "search"]));
    assert_eq!(allowed["selected_context_read_configured"], true);
    assert_eq!(allowed["local_worker_tools"], serde_json::json!([]));

    let mut expected = original.clone();
    expected["revision"] = Value::from(3);
    expected["profiles"][0]["tools"] = serde_json::json!(["read", "search"]);
    assert_eq!(
        list()?,
        expected,
        "the second profile and all other fields are unchanged"
    );
    let bytes = fs::read(lab.catalog.path().join(DATA))?;
    let same: Value = serde_json::from_str(&good(lab.permissions(
        "chat",
        "3",
        &["--confirm", "search", "read"],
    )?)?)?;
    assert_eq!(same, allowed);
    assert_eq!(bytes, fs::read(lab.catalog.path().join(DATA))?);
    let removed: Value = serde_json::from_str(&good(lab.permissions(
        "chat",
        "3",
        &["--confirm", "none"],
    )?)?)?;
    assert_eq!(removed["revision"], 4);
    assert_eq!(removed["configured"], serde_json::json!([]));
    assert_eq!(removed["selected_context_read_configured"], false);
    assert_eq!(list()?["profiles"][1], original["profiles"][1]);
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());
    Ok(())
}

impl ModelProfileFixture {
    fn host_key(&self) -> Result<String, Box<dyn Error>> {
        let json = good(self.command("chat").arg("nodes").output()?)?;
        let view: Value = serde_json::from_str(&json)?;
        let nodes = view["nodes"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing nodes"))?;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["location"], "local_secondary");
        assert_eq!(nodes[0]["backend"], "cpu");
        assert_eq!(nodes[0]["slot"], 1);
        Ok(nodes[0]["host_key"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing local host key"))?
            .into())
    }

    fn pin_local_node(&self, revision: &str) -> Result<String, Box<dyn Error>> {
        good(
            self.command("chat")
                .args([
                    "select-node",
                    revision,
                    "reader",
                    "--confirm",
                    "local-cpu",
                    &self.host_key()?,
                ])
                .output()?,
        )
    }
}

#[test]
fn owner_pins_the_observed_local_installation_and_refuses_a_moved_profile() -> TestResult {
    let lab = ModelProfileFixture::new()?;
    let key = lab.host_key()?;
    assert_eq!(key.len(), 64);
    assert_eq!(key, lab.host_key()?);
    let before = fs::read(lab.catalog.path().join(DATA))?;
    let wrong = if key == "0".repeat(64) {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };
    for (chat, rev, confirm, hash) in [
        ("other", "1", "--confirm", key.as_str()),
        ("chat", "0", "--confirm", key.as_str()),
        ("chat", "1", "--no-confirm", key.as_str()),
        ("chat", "1", "--confirm", wrong.as_str()),
    ] {
        let rejected = lab
            .command(chat)
            .args(["select-node", rev, "reader", confirm, "local-cpu", hash])
            .output()?;
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
    }
    assert_eq!(fs::read(lab.catalog.path().join(DATA))?, before);
    let source: Value = serde_json::from_str(EDIT)?;
    let saved: Value = serde_json::from_str(&lab.pin_local_node("1")?)?;
    assert_eq!(saved["revision"], 2);
    assert_eq!(saved["host_key"], key);
    assert_eq!(saved["mode"], "local_cpu");
    assert_eq!(saved["capacity_checked"], false);
    assert_eq!(saved["matches_local_route"], true);
    assert_eq!(
        serde_json::from_str::<Value>(&lab.pin_local_node("2")?)?,
        saved
    );
    let list: Value = serde_json::from_str(&good(lab.command("chat").arg("list").output()?)?)?;
    for field in ["id", "role", "tools", "local_model"] {
        assert_eq!(list["profiles"][0][field], source[field]);
    }
    let mut different: Value = serde_json::from_slice(&fs::read(lab.catalog.path().join(DATA))?)?;
    // Simulate restoring a catalog from another Linux installation, not an
    // external host or fabricated hardware validation.
    different["profiles"][0]["node"]["local_cpu"]["host"] = serde_json::to_value([42_u8; 32])?;
    fs::write(
        lab.catalog.path().join(DATA),
        serde_json::to_vec(&different)?,
    )?;
    let query: Value = serde_json::from_str(&good(
        lab.command("chat").args(["node", "2", "reader"]).output()?,
    )?)?;
    assert_eq!(query["matches_local_route"], false);
    let candidate = lab
        .command("chat")
        .args(["run-local", "2", "reader"])
        .arg(lab.store.path())
        .arg("/nonexistent-f15-bridge")
        .args([&"a".repeat(64), "8", "--confirm-isolated-cpu"])
        .output()?;
    assert!(!candidate.status.success() && candidate.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&candidate.stderr).contains("selected CPU host is unavailable")
    );
    assert!(!lab.catalog.path().join("dispatch-intents.v1.json").exists());
    let reset: Value = serde_json::from_str(&good(
        lab.command("chat")
            .args(["select-node", "2", "reader", "--confirm", "automatic"])
            .output()?,
    )?)?;
    assert_eq!(reset["mode"], "automatic");
    assert_eq!(reset["revision"], 3);
    assert_eq!(reset["matches_local_route"], true);
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_cancels_only_the_exact_active_task_and_keeps_earlier_results() -> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let lab = ModelProfileFixture::new()?;
    let imported = lab.import(&gguf)?;
    good(lab.select("chat", "1", &imported.manifest_sha256)?)?;

    // The first task goes through the real bridge. The second exact child
    // pauses itself, so stale/current requests are checked without a race.
    let marker = lab.instance.path().join("first-bridge-started");
    let shim = lab.instance.path().join("pause-second-bridge");
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nif test -e {marker}; then kill -STOP \"$$\"; exit 1; fi\n: > {marker}\nexec {bridge} \"$@\"\n",
            marker = quote(&marker),
            bridge = quote(&executable),
        ),
    )?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700))?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&shim)?));
    let mut command = lab.command("chat");
    command
        .args(["run-local-chain", "2", "reader"])
        .arg(lab.store.path())
        .arg(&shim)
        .args([&hash, "32", "--confirm-isolated-cpu", "--control-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let mut stream = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?,
    );
    let mut line = String::new();
    input.write_all(b"hello\nbye\n").await?;
    tokio::time::timeout(Duration::from_secs(8), stream.read_line(&mut line)).await??;
    let first: Value = serde_json::from_str(&line)?;
    assert_eq!(first["status"], "running");
    assert_eq!(first["task"], "local-task");
    let key = first["run"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing run key"))?;
    let stale = first["cancel"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing first cancel nonce"))?;
    line.clear();
    tokio::time::timeout(Duration::from_secs(8), stream.read_line(&mut line)).await??;
    let review: Value = serde_json::from_str(&line)?;
    assert_eq!(review["status"], "awaiting_review");
    assert_eq!(review["task"], "local-task");
    let confirm = review["review"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing review nonce"))?;
    assert_ne!(confirm, stale);
    // A correctly shaped cancellation after reap is not a review decision.
    input
        .write_all(format!("cancel local-task {stale}\naccept {confirm}\n").as_bytes())
        .await?;

    line.clear();
    tokio::time::timeout(Duration::from_secs(8), stream.read_line(&mut line)).await??;
    let second: Value = serde_json::from_str(&line)?;
    assert_eq!(second["status"], "running");
    assert_eq!(second["task"], "local-followup");
    assert_eq!(second["run"], key);
    let nonce = second["cancel"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing second cancel nonce"))?;
    assert_ne!(nonce, stale);
    let intent = lab.catalog.path().join("dispatch-intents.v1.json");
    let live: Value = serde_json::from_slice(&fs::read(&intent)?)?;
    assert_eq!(live["closed"][0]["tasks"][0]["outcome"], "accepted");
    let child_pid = live["launches"][1]["process"]["worker"]["pid"]
        .as_u64()
        .ok_or_else(|| io::Error::other("missing followup PID"))?;
    input
        .write_all(format!("cancel local-followup {stale}\ncancel local-task {nonce}\n").as_bytes())
        .await?;
    // The paused fixture cannot finish on its own. Neither incorrect
    // request may yield a terminal response or close the worker.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), stream.fill_buf())
            .await
            .is_err()
    );
    let proc_dir = Path::new("/proc").join(child_pid.to_string());
    assert!(proc_dir.exists());

    input
        .write_all(format!("cancel local-followup {nonce}\n").as_bytes())
        .await?;
    drop(input);
    line.clear();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_string(&mut line)).await??;
    good(child.wait_with_output().await?)?;
    let terminal: Value = serde_json::from_str(&line)?;
    assert_eq!(terminal["status"], "incomplete");
    assert_eq!(terminal["run"], key);
    assert_eq!(terminal["tasks"][0]["status"], "accepted");
    assert_eq!(terminal["tasks"][1]["status"], "cancelled");
    assert!(terminal["tasks"][1].get("approved_result").is_none());
    assert!(!line.contains("generation"));
    assert!(!proc_dir.exists());
    let finished: Value = serde_json::from_slice(&fs::read(&intent)?)?;
    assert_eq!(finished["closed"][1]["tasks"][0]["outcome"], "cancelled");
    assert!(finished["closed"][1]["tasks"][0]["reported_tokens"].is_null());
    let history = good(
        lab.command("chat")
            .args(["status", "--run", key, "--task", "local-followup"])
            .output()?,
    )?;
    let status: Value = serde_json::from_str(&history)?;
    assert_eq!(status["task"]["outcome"], "cancelled");
    assert!(status["task"]["reported_tokens"].is_null());
    assert!(!history.contains(nonce));
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_control_disconnect_does_not_cancel_worker_or_accept_result() -> TestResult {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let bridge = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let lab = ModelProfileFixture::new()?;
    let imported = lab.import(&gguf)?;
    good(lab.select("chat", "1", &imported.manifest_sha256)?)?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&bridge)?));
    let mut command = run_local_cli(&lab, "chat", "2", &bridge, &hash, "--confirm-isolated-cpu");
    command.arg("--control-stdin");
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    input.write_all(b"hello\n").await?;
    drop(input);
    let response = good(
        tokio::time::timeout(std::time::Duration::from_secs(8), child.wait_with_output()).await??,
    )?;
    let records: Vec<Value> = response
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let [start, review, terminal] = records.as_slice() else {
        return Err(io::Error::other("expected three protocol frames").into());
    };
    assert_eq!(start["status"], "running");
    assert_eq!(review["status"], "awaiting_review");
    assert_eq!(review["generation"]["text"], "aaa");
    assert_eq!(terminal["status"], "rejected");
    assert_eq!(terminal["run"], start["run"]);
    assert!(terminal.get("approved_result").is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned Linux libllama bridge and a synthetic GGUF; see F15 ADR"]
async fn owner_cli_parent_receives_only_the_approved_child_artifact() -> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&executable)?));

    for choice in ["return", "accept", "stale"] {
        let lab = ModelProfileFixture::new()?;
        let imported = lab.import(&gguf)?;
        good(lab.select("chat", "1", &imported.manifest_sha256)?)?;
        let mut create = lab
            .command("chat")
            .args(["create", "2"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let parent_profile = EDIT
            .replace("reader", "main")
            .replace("researcher", "reviewer");
        create
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?
            .write_all(parent_profile.as_bytes())?;
        good(create.wait_with_output()?)?;
        let command = |revision: &str, recipient: &str| {
            let mut c = lab.command("chat");
            c.args(["run-local-parent", revision, "reader", recipient])
                .arg(lab.store.path())
                .arg(&executable)
                .args([&hash, "8", "256", "--confirm-isolated-cpu"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            c
        };
        let missing = command("3", "main").output()?;
        assert!(!missing.status.success() && missing.stdout.is_empty());
        good(
            lab.command("chat")
                .args(["select-model", "3", "main"])
                .arg(lab.store.path())
                .arg(&imported.manifest_sha256)
                .output()?,
        )?;
        let same = command("4", "reader").output()?;
        assert!(!same.status.success() && same.stdout.is_empty());
        let journal = lab.catalog.path().join("dispatch-intents.v1.json");
        assert!(!journal.exists());

        let mut child = tokio::process::Command::from(command("4", "main"))
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let mut out = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
        );
        input.write_all(b"hello\nsummarize\n").await?;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(8), out.read_line(&mut line)).await??;
        let child_preview: Value = serde_json::from_str(&line)?;
        assert_eq!(child_preview["task"], "local-task");
        assert_eq!(child_preview["return_to_parent_allowed"], true);
        assert_eq!(child_preview["generation"]["text"], "aaa");
        let checkpoint: Value = serde_json::from_slice(&fs::read(&journal)?)?;
        assert_eq!(checkpoint["entries"].as_array().map(Vec::len), Some(1));
        let challenge = child_preview["review"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing challenge"))?;
        let choice_line = if choice == "stale" {
            format!("return {}\n", "0".repeat(64))
        } else {
            format!("{choice} {challenge}\n")
        };
        input.write_all(choice_line.as_bytes()).await?;
        if choice == "return" {
            line.clear();
            tokio::time::timeout(Duration::from_secs(8), out.read_line(&mut line)).await??;
            let main: Value = serde_json::from_str(&line)?;
            assert_eq!(main["status"], "awaiting_review");
            assert_eq!(main["task"], "local-parent");
            assert!(main.get("return_to_parent_allowed").is_none());
            let during: Value = serde_json::from_slice(&fs::read(&journal)?)?;
            assert_eq!(during["entries"].as_array().map(Vec::len), Some(2));
            assert_eq!(during["closed"][0]["tasks"][0]["agent"], "reader");
            let main_review = main["review"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing parent challenge"))?;
            assert_ne!(main_review, challenge);
            input
                .write_all(format!("export {main_review}\n").as_bytes())
                .await?;
        }
        drop(input);
        line.clear();
        tokio::time::timeout(Duration::from_secs(8), out.read_to_string(&mut line)).await??;
        good(child.wait_with_output().await?)?;
        let terminal: Value = serde_json::from_str(&line)?;
        let key = terminal["run"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing run key"))?;
        assert!(terminal["tasks"][0].get("approved_result").is_none());
        if choice == "return" {
            assert_eq!(terminal["status"], "accepted");
            let child_hash = format!(
                "{:x}",
                Sha256::digest(br#"{"text":"aaa","prompt_tokens":5,"completion_tokens":3}"#)
            );
            let exact = format!(
                r#"{{"version":1,"task":"summarize","reviewed_subagent_text":"aaa","artifact_sha256":"{child_hash}"}}"#
            );
            assert_eq!(
                terminal["tasks"][1]["approved_result"]["snapshot_sha256"],
                format!("{:x}", Sha256::digest(exact))
            );
            let view = good(
                lab.command("chat")
                    .args(["status", "--run", key, "--task", "local-parent"])
                    .output()?,
            )?;
            let parent_status: Value = serde_json::from_str(&view)?;
            assert_eq!(parent_status["task"]["agent"], "main");
            assert_eq!(parent_status["task"]["outcome"], "accepted");
            assert!(!view.contains("summarize") && !view.contains("\"aaa\""));
        } else {
            assert_eq!(terminal["status"], "incomplete");
            assert_eq!(terminal["tasks"][1]["status"], "not_started");
            assert_eq!(terminal["tasks"][1]["reason"], "not_forwarded");
            let after: Value = serde_json::from_slice(&fs::read(&journal)?)?;
            assert_eq!(after["entries"].as_array().map(Vec::len), Some(1));
            assert_eq!(
                terminal["tasks"][0]["status"],
                if choice == "accept" {
                    "accepted"
                } else {
                    "rejected"
                }
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires Linux bridge with proposal-v1 and synthetic GGUF; see F15 ADR"]
async fn owner_cli_principal_proposes_and_only_exact_approval_dispatches() -> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&executable)?));
    for action in ["delegate", "accept", "stale", "model-stops"] {
        let lab = ModelProfileFixture::new()?;
        let imported = lab.import(&gguf)?;
        good(lab.select("chat", "1", &imported.manifest_sha256)?)?;
        let mut add = lab
            .command("chat")
            .args(["create", "2"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        add.stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?
            .write_all(EDIT.replace("reader", "main").as_bytes())?;
        good(add.wait_with_output()?)?;
        let main_model = if action == "model-stops" {
            // Derive a second synthetic fixture by moving the only positive
            // output row from token a to b. Strictly pin the source format.
            let mut bytes = fs::read(&gguf)?;
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                "f554b2076a04eb9c008d484d6302cc0595ba2cadb59d81eea83fd3e8f65a1571"
            );
            let (a, b) = bytes[0xc980..0xca80].split_at_mut(128);
            a.swap_with_slice(b);
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                "a371d15ede37b5ceed66f8402566682fd27ba0239256fd885cae277794ec4b49"
            );
            let fixture = lab.instance.path().join("f15-synthetic-stop.gguf");
            fs::write(&fixture, bytes)?;
            lab.import(&fixture)?.manifest_sha256
        } else {
            imported.manifest_sha256.clone()
        };
        good(
            lab.command("chat")
                .args(["select-model", "3", "main"])
                .arg(lab.store.path())
                .arg(main_model)
                .output()?,
        )?;
        let mut c = lab.command("chat");
        c.args(["run-local-delegate", "4", "main", "reader"])
            .arg(lab.store.path())
            .arg(&executable)
            .args([&hash, "256", "8", "--confirm-isolated-cpu"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = tokio::process::Command::from(c)
            .kill_on_drop(true)
            .spawn()?;
        let mut input = process
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let mut output = BufReader::new(
            process
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
        );
        input.write_all(b"summarize\nhello\n").await?;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(8), output.read_line(&mut line)).await??;
        let proposal: Value = serde_json::from_str(&line)?;
        if action == "model-stops" {
            assert_eq!(proposal["status"], "incomplete");
            assert_eq!(proposal["tasks"][0]["status"], "no_delegation");
            assert_eq!(proposal["tasks"][1]["reason"], "not_authorized");
            drop(input);
            good(process.wait_with_output().await?)?;
            let journal: Value = serde_json::from_slice(&fs::read(
                lab.catalog.path().join("dispatch-intents.v1.json"),
            )?)?;
            assert_eq!(journal["entries"].as_array().map(Vec::len), Some(1));
            continue;
        }
        assert_eq!(proposal["status"], "awaiting_delegation");
        assert_eq!(proposal["task"], "local-proposal");
        assert_eq!(proposal["proposal"]["agent"], "reader");
        assert_eq!(proposal["proposal"]["task"], "hello");
        let exact = br#"{"allowed_subagent":"reader","allowed_task":"hello","decision":"a = delegate this exact task, b = do not delegate","goal":"summarize","version":1}"#;
        assert_eq!(
            proposal["proposal"]["proposal_sha256"],
            format!("{:x}", Sha256::digest(exact))
        );
        let file = lab.catalog.path().join("dispatch-intents.v1.json");
        let before: Value = serde_json::from_slice(&fs::read(&file)?)?;
        assert_eq!(before["entries"].as_array().map(Vec::len), Some(1));
        assert_eq!(before["entries"][0]["task"], "local-proposal");
        let nonce = proposal["review"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing nonce"))?;
        let command = if action == "stale" {
            format!("delegate {}\n", "0".repeat(64))
        } else {
            format!("{action} {nonce}\n")
        };
        input.write_all(command.as_bytes()).await?;
        if action == "delegate" {
            line.clear();
            tokio::time::timeout(Duration::from_secs(8), output.read_line(&mut line)).await??;
            let child: Value = serde_json::from_str(&line)?;
            assert_eq!(child["task"], "local-delegated");
            assert_eq!(child["generation"]["text"], "aaa");
            let during: Value = serde_json::from_slice(&fs::read(&file)?)?;
            assert_eq!(during["entries"].as_array().map(Vec::len), Some(2));
            assert_eq!(during["closed"][0]["tasks"][0]["outcome"], "accepted");
            assert_eq!(during["closed"][0]["tasks"][0]["agent"], "main");
            let review = child["review"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing child nonce"))?;
            assert_ne!(review, nonce);
            input
                .write_all(format!("export {review}\n").as_bytes())
                .await?;
        }
        drop(input);
        line.clear();
        tokio::time::timeout(Duration::from_secs(8), output.read_to_string(&mut line)).await??;
        good(process.wait_with_output().await?)?;
        let terminal: Value = serde_json::from_str(&line)?;
        if action == "delegate" {
            assert_eq!(terminal["status"], "accepted");
            assert_eq!(
                terminal["tasks"][1]["approved_result"]["snapshot_sha256"],
                format!("{:x}", Sha256::digest(b"hello"))
            );
        } else {
            assert_eq!(terminal["status"], "incomplete");
            assert_eq!(terminal["tasks"][0]["status"], "rejected");
            assert_eq!(terminal["tasks"][1]["reason"], "not_authorized");
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(&file)?)?["entries"]
                    .as_array()
                    .map(Vec::len),
                Some(1)
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires two allowed Linux cores, pinned bridge and synthetic GGUF; see F15 ADR"]
async fn owner_cli_parallel_has_two_live_workers_on_disjoint_cpu_partitions() -> TestResult {
    use sha2::{Digest, Sha256};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture_path = |key| -> io::Result<std::path::PathBuf> {
        std::env::var_os(key)
            .map(Into::into)
            .ok_or_else(|| io::Error::other("missing fixture path"))
    };
    let executable = fixture_path("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
    let gguf = fixture_path("RUSTOLLAMA_F15_GGUF")?;
    let lab = ModelProfileFixture::new()?;
    let imported = lab.import(&gguf)?;
    good(lab.select("chat", "1", &imported.manifest_sha256)?)?;
    let mut add = lab
        .command("chat")
        .args(["create", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    add.stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?
        .write_all(EDIT.replace("reader", "second").as_bytes())?;
    good(add.wait_with_output()?)?;
    good(
        lab.command("chat")
            .args(["select-model", "3", "second"])
            .arg(lab.store.path())
            .arg(&imported.manifest_sha256)
            .output()?,
    )?;
    let shim = lab.instance.path().join("pause-both-bridges");
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nkill -STOP \"$$\"\nexec {} \"$@\"\n",
            quote(&executable)
        ),
    )?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700))?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&shim)?));
    let mut command = lab.command("chat");
    command
        .args(["run-local-parallel", "4", "reader", "second"])
        .arg(lab.store.path())
        .arg(&shim)
        .args([&hash, "8", "8", "--confirm-isolated-cpu"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut process = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    let mut input = process
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let mut output = BufReader::new(
        process
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?,
    );
    input.write_all(b"hello\nhello\n").await?;
    let file = lab.catalog.path().join("dispatch-intents.v1.json");
    let parallel = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(bytes) = fs::read(&file) {
                let state: Value = serde_json::from_slice(&bytes)?;
                if state["launches"].as_array().is_some_and(|a| a.len() == 2) {
                    break Ok::<Value, Box<dyn Error>>(state);
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    assert!(parallel.get("closed").is_none());
    assert_eq!(
        parallel["entries"][0]["node"],
        parallel["entries"][1]["node"]
    );
    assert_ne!(
        parallel["entries"][0]["cpu_partition"]["logical"],
        parallel["entries"][1]["cpu_partition"]["logical"]
    );
    let mut pids = Vec::new();
    for launch in parallel["launches"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing launches"))?
    {
        let raw = launch["process"]["worker"]["pid"]
            .as_i64()
            .ok_or_else(|| io::Error::other("missing PID"))?;
        let pid = rustix::process::Pid::from_raw(i32::try_from(raw)?)
            .ok_or_else(|| io::Error::other("invalid PID"))?;
        let path = Path::new("/proc").join(raw.to_string()).join("status");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if fs::read_to_string(&path)?
                    .lines()
                    .any(|line| line.starts_with("State:\tT"))
                {
                    break Ok::<(), io::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await??;
        pids.push(pid);
    }
    assert_eq!(pids.len(), 2);
    assert_ne!(pids[0], pids[1]);
    // Both real children exist before either can finish. Each now execs
    // llama.cpp with its own kernel affinity and independently frozen input.
    for pid in &pids {
        rustix::process::kill_process(*pid, rustix::process::Signal::CONT)?;
    }
    let mut nonces = Vec::new();
    for id in ["local-parallel-a", "local-parallel-b"] {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(8), output.read_line(&mut line)).await??;
        let reviewed: Value = serde_json::from_str(&line)?;
        assert_eq!(reviewed["status"], "awaiting_review");
        assert_eq!(reviewed["task"], id);
        assert_eq!(reviewed["generation"]["text"], "aaa");
        let nonce = reviewed["review"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing review key"))?;
        nonces.push(nonce.to_owned());
        input
            .write_all(format!("export {nonce}\n").as_bytes())
            .await?;
    }
    assert_ne!(nonces[0], nonces[1]);
    drop(input);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(8), output.read_to_string(&mut line)).await??;
    good(process.wait_with_output().await?)?;
    let closed: Value = serde_json::from_str(&line)?;
    assert_eq!(closed["status"], "accepted");
    assert_ne!(closed["tasks"][0]["cpu"], closed["tasks"][1]["cpu"]);
    for i in [0, 1] {
        assert_eq!(
            closed["tasks"][i]["approved_result"]["generation"]["completion_tokens"],
            3
        );
        assert!(
            !Path::new("/proc")
                .join(pids[i].as_raw_nonzero().to_string())
                .exists()
        );
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&file)?)?["closed"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    Ok(())
}
