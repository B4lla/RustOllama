#![cfg(target_os = "linux")]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};
type TestResult = Result<(), Box<dyn std::error::Error>>;
fn cli(args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .args(args)
        .output()
}
fn success(args: &[&str]) -> TestResult {
    let out = cli(args)?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}
#[test]
fn canonical_pages_are_scoped_bounded_and_not_dispatch_authority() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-workspace", d, "w"])?;
    success(&["lab-create-project", d, "p", "w"])?;
    for (kind, id, query) in [
        ("global", "global", vec!["cas", "artifact", "-", "16"]),
        ("project", "p", vec!["schedules", "-", "16"]),
        ("workspace", "w", vec!["workspace-head"]),
    ] {
        let mut args = vec!["lab-canonical-metadata", d, kind, id];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["physical_verified"], false);
        assert_eq!(v["dispatch_authorized"], false);
        assert_eq!(v["source"], "canonical-f01-metadata");
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "project",
            "missing",
            "schedules",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "cas",
            "artifact",
            "-",
            "65",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "workspace",
            "w",
            "model-revisions",
            "m",
            "0",
            "16",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    success(&["lab-retire-project", d, "p", "--confirm"])?;
    assert!(
        !cli(&[
            "lab-canonical-metadata",
            d,
            "project",
            "p",
            "schedules",
            "-",
            "16"
        ])?
        .status
        .success()
    );
    Ok(())
}

#[test]
fn context_attachments_and_provider_metadata_do_not_leak_secrets_or_authorize_reconnect()
-> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-workspace", d, "w"])?;
    success(&["lab-create-chat", d, "chat"])?;
    success(&["lab-create-session", d, "s", "chat"])?;
    for (scope, id, query) in [
        ("workspace", "w", vec!["attachments", "-", "16"]),
        ("session", "s", vec!["context", "-"]),
        (
            "global",
            "global",
            vec!["provider-accounts", "-", "-", "16"],
        ),
        (
            "global",
            "global",
            vec!["provider-sessions", "-", "16", "100"],
        ),
    ] {
        let mut args = vec!["lab-canonical-metadata", d, scope, id];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["dispatch_authorized"], false);
        if v["result"]["kind"] == "provider-sessions" {
            assert_eq!(v["result"]["reconnect_authorized"], false);
        }
        let raw = String::from_utf8(out.stdout)?;
        for forbidden in ["credential_ref", "vault_ref", "thread_ref", "evidence_ref"] {
            assert!(!raw.contains(forbidden));
        }
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "workspace",
            "w",
            "context",
            "-",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "provider-accounts",
            "a",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "provider-sessions",
            "-",
            "17",
            "100",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn extension_question_and_tool_projections_are_not_execution_grants() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-chat", d, "chat"])?;
    success(&["lab-create-session", d, "s", "chat"])?;
    for (scope, id, query) in [
        ("global", "global", vec!["extensions", "-", "16"]),
        ("session", "s", vec!["questions", "-", "16"]),
        ("session", "s", vec!["tool-intents", "-", "16"]),
        ("global", "global", vec!["tool-policies", "0", "16"]),
    ] {
        let mut args = vec!["lab-canonical-metadata", d, scope, id];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["dispatch_authorized"], false);
        if v["result"]["kind"] == "questions" {
            assert_eq!(v["result"]["resume_authorized"], false);
        } else {
            assert_eq!(v["result"]["execution_authorized"], false);
        }
        assert_eq!(v["result"]["records"], serde_json::json!([]));
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "questions",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "session",
            "s",
            "tool-intents",
            "-",
            "65",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "session",
            "s",
            "tool-audit",
            "missing",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "session",
            "s",
            "question-answers",
            "missing",
            "0",
            "16",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn distributed_metadata_queries_are_scoped_and_do_not_grant_runtime_authority() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-workspace", d, "w"])?;
    success(&["lab-create-project", d, "p", "w"])?;
    for (scope, id, query, flag) in [
        ("project", "p", vec!["memory-consent"], "export_authorized"),
        (
            "project",
            "p",
            vec!["project-roots", "-", "16"],
            "filesystem_authorized",
        ),
        (
            "workspace",
            "w",
            vec!["snapshot-leases", "-", "16"],
            "transfer_authorized",
        ),
        (
            "workspace",
            "w",
            vec!["patch-bundles", "-", "16"],
            "apply_authorized",
        ),
        (
            "project",
            "p",
            vec!["test-jobs", "-", "16"],
            "execution_authorized",
        ),
    ] {
        let mut args = vec!["lab-canonical-metadata", d, scope, id];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["dispatch_authorized"], false);
        assert_eq!(v["physical_verified"], false);
        assert_eq!(v["result"][flag], false);
        if v["result"]["kind"] == "memory-consent" {
            assert!(v["result"]["record"].is_null());
        } else {
            assert_eq!(v["result"]["records"], serde_json::json!([]));
        }
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "project",
            "p",
            "node-inventory",
            "node",
            "1",
            "100",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "workspace",
            "w",
            "memory-consent",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "project",
            "p",
            "snapshot-leases",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "project",
            "p",
            "test-jobs",
            "-",
            "65",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    success(&["lab-retire-project", d, "p", "--confirm"])?;
    assert!(
        !cli(&[
            "lab-canonical-metadata",
            d,
            "project",
            "p",
            "test-jobs",
            "-",
            "16"
        ])?
        .status
        .success()
    );
    Ok(())
}

#[test]
fn saved_inventory_is_not_physical_verification_or_payload_access() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-workspace", d, "w"])?;
    for (scope, id, query, flag) in [
        (
            "global",
            "global",
            vec!["installed-models", "-", "-", "16"],
            "inference_authorized",
        ),
        (
            "workspace",
            "w",
            vec!["saved-attachments", "-", "16"],
            "payload_access_authorized",
        ),
    ] {
        let mut args = vec!["lab-canonical-metadata", d, scope, id];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["physical_verified"], false);
        assert_eq!(v["result"][flag], false);
        assert_eq!(v["result"]["records"], serde_json::json!([]));
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "installed-models",
            "m",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "saved-attachments",
            "-",
            "16",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "workspace",
            "w",
            "saved-attachments",
            "-",
            "17",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn compaction_queries_do_not_attest_idleness_or_authorize_execution() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-chat", d, "chat"])?;
    success(&["lab-create-session", d, "s", "chat"])?;
    for query in [
        vec!["compaction-policy"],
        vec!["compaction-assessment", "1", "100", "manual"],
        vec!["compaction-attempt", "a"],
    ] {
        let mut args = vec!["lab-canonical-metadata", d, "session", "s"];
        args.extend(query);
        let out = cli(&args)?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["result"]["execution_authorized"], false);
        if v["result"]["kind"] == "compaction-assessment" {
            assert_eq!(v["result"]["runtime_idle_verified"], false);
            assert_eq!(v["result"]["readiness"], "NoPolicy");
            assert_eq!(v["result"]["count"]["kind"], "unknown");
        } else {
            assert!(v["result"]["record"].is_null());
        }
    }
    for args in [
        vec![
            "lab-canonical-metadata",
            d,
            "global",
            "global",
            "compaction-policy",
        ],
        vec![
            "lab-canonical-metadata",
            d,
            "session",
            "s",
            "compaction-assessment",
            "1",
            "100",
            "force",
        ],
    ] {
        let out = cli(&args)?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    Ok(())
}
