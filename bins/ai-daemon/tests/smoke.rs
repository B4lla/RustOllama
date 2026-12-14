use std::{io, process::Command};

#[test]
fn offline_commands_create_backup_restore_and_refuse_overwrite() -> io::Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let c = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        for dir in [&a, &b, &c] {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let out = Command::new(exe).arg("init").arg(a.path()).output()?;
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(exe).arg("status").arg(a.path()).output()?;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!(
        "schema={} wal=true runs=0 interrupted=0",
        ai_persistence::CURRENT_SCHEMA_VERSION
    )));
    assert!(
        Command::new(exe)
            .arg("check")
            .arg(a.path())
            .output()?
            .status
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("check")
            .arg(c.path())
            .output()?
            .status
            .success()
    );
    let preflight = Command::new(exe)
        .arg("lab-backup-preflight")
        .arg(a.path())
        .output()?;
    assert!(preflight.status.success());
    let preflight = String::from_utf8_lossy(&preflight.stdout);
    assert!(preflight.contains("cas=unknown fixture_blocked=false backup_authorized=false"));
    assert!(preflight.contains("table=maintenance_history rows=0"));
    let backup = b.path().join("snapshot.sqlite3");
    assert!(
        Command::new(exe)
            .arg("lab-backup")
            .arg(a.path())
            .arg(&backup)
            .status()?
            .success()
    );
    assert!(
        Command::new(exe)
            .arg("lab-restore")
            .arg(&backup)
            .arg(c.path())
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("lab-restore")
            .arg(&backup)
            .arg(c.path())
            .output()?
            .status
            .success()
    );
    assert!(!Command::new(exe).arg("invalid").output()?.status.success());
    Ok(())
}

#[test]
fn policy_preferences_survive_separate_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(
        Command::new(exe)
            .arg("init")
            .arg(dir.path())
            .status()?
            .success()
    );
    let before = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(before.status.success());
    let before = String::from_utf8_lossy(&before.stdout);
    assert!(
        before.contains("api_budget_eur=0 billable_api=false paid_fallback=false auto_push=false")
    );
    assert!(before.contains("autostart_requested=false autostart_activation=unavailable"));
    assert!(
        Command::new(exe)
            .arg("set-autostart")
            .arg(dir.path())
            .arg("on")
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("set-autostart")
            .arg(dir.path())
            .arg("invalid")
            .status()?
            .success()
    );
    let after = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(after.status.success());
    assert!(
        String::from_utf8_lossy(&after.stdout)
            .contains("autostart_requested=true autostart_activation=unavailable")
    );
    assert!(
        !Command::new(exe)
            .arg("backup")
            .arg(dir.path())
            .arg(dir.path().join("snapshot.sqlite3"))
            .status()?
            .success()
    );
    assert!(!dir.path().join("snapshot.sqlite3").exists());
    Ok(())
}

#[test]
fn fixed_check_job_runs_across_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(
        Command::new(exe)
            .arg("init")
            .arg(dir.path())
            .status()?
            .success()
    );
    let job = |command: &str, id: &str| {
        Command::new(exe)
            .arg(command)
            .arg(dir.path())
            .arg(id)
            .output()
    };
    assert!(job("queue-check-job", "first")?.status.success());
    assert!(!job("queue-check-job", "first")?.status.success());
    assert!(job("run-check-job", "first")?.status.success());
    let result = job("check-job-status", "first")?;
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("state=passed"));
    assert!(!job("run-check-job", "first")?.status.success());
    let journal = job("lab-check-job-history", "first")?;
    assert!(journal.status.success());
    let journal = String::from_utf8_lossy(&journal.stdout);
    assert_eq!(journal.lines().count(), 3);
    assert!(journal.contains("seq=1 source=queued state=queued"));
    assert!(journal.contains("seq=2 source=transition state=running"));
    assert!(journal.contains("seq=3 source=transition state=passed"));
    assert!(!job("lab-check-job-history", "missing")?.status.success());
    assert!(job("queue-check-job", "second")?.status.success());
    assert!(job("cancel-check-job", "second")?.status.success());
    assert!(!job("run-check-job", "second")?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_history_roundtrip_and_confirmation() -> io::Result<()> {
    use std::{fs, io::Write, os::unix::fs::PermissionsExt, process::Stdio};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(!call("lab-create-chat", &["chat"])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    let input = |cmd: &str, args: &[&str], data: &[u8]| -> io::Result<std::process::Output> {
        let mut child = Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        stdin.write_all(data)?;
        drop(stdin);
        child.wait_with_output()
    };
    assert!(
        !input("lab-create-chat", &["chat", "--title-stdin"], b"bad\n")?
            .status
            .success()
    );
    assert!(
        input(
            "lab-create-chat",
            &["chat", "--title-stdin"],
            b"First title"
        )?
        .status
        .success()
    );
    assert!(
        input("lab-rename-chat", &["chat"], b"Second title")?
            .status
            .success()
    );
    let listed = call("lab-list-chats", &[])?;
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("title=Second title"));
    for _ in 0..2 {
        let appended = input(
            "lab-append-message",
            &["chat", "m1", "user"],
            b"fixture\x1b[31m",
        )?;
        assert!(appended.status.success());
        assert_eq!(
            String::from_utf8_lossy(&appended.stdout).trim(),
            "sequence=1"
        );
    }
    assert!(
        !input(
            "lab-append-message",
            &["chat", "m1", "assistant"],
            b"fixture\x1b[31m"
        )?
        .status
        .success()
    );
    let read = call("lab-read-messages", &["chat", "0"])?;
    assert!(read.status.success());
    let text = String::from_utf8_lossy(&read.stdout);
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("body=fixture\\u{1b}[31m"));
    assert!(!text.contains('\x1b'));
    assert!(!call("lab-delete-chat", &["chat"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-read-messages", &["chat", "0"])?.stdout.is_empty());
    assert!(call("lab-list-chats", &[])?.stdout.is_empty());
    assert!(
        !input("lab-rename-chat", &["chat"], b"Not revived")?
            .status
            .success()
    );
    assert!(!call("lab-create-chat", &["chat"])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_session_reference_lifecycle() -> io::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    assert!(call("lab-create-chat", &["chat"])?.status.success());
    assert!(
        call("lab-create-session", &["s1", "chat"])?
            .status
            .success()
    );
    assert!(
        !call("lab-create-session", &["s1", "chat"])?
            .status
            .success()
    );
    let listed = call("lab-list-sessions", &[])?;
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("closed_ms=none logical_only=true"));
    assert!(
        !call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-close-session", &["s1"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(
        !call("lab-create-session", &["s2", "chat"])?
            .status
            .success()
    );
    assert!(call("check", &[])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_project_catalog_lifecycle() -> io::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    assert!(call("lab-create-workspace", &["w"])?.status.success());
    assert!(call("lab-create-project", &["p", "w"])?.status.success());
    assert!(!call("lab-rename-project", &["p", " "])?.status.success());
    assert!(
        call("lab-rename-project", &["p", "Investigación Intel"])?
            .status
            .success()
    );
    assert!(call("lab-create-chat", &["chat"])?.status.success());
    assert!(call("lab-bind-project", &["chat", "p"])?.status.success());
    assert!(call("lab-create-session", &["s", "chat"])?.status.success());
    let result = call("lab-session-project", &["s"])?;
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("workspace=w project=p"));
    assert!(
        !call("lab-retire-project", &["p", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-close-session", &["s"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(!call("lab-retire-project", &["p"])?.status.success());
    assert!(
        call("lab-retire-project", &["p", "--confirm"])?
            .status
            .success()
    );
    assert!(
        !call("lab-rename-project", &["p", "Otro nombre"])?
            .status
            .success()
    );
    assert!(
        call("lab-retire-workspace", &["w", "--confirm"])?
            .status
            .success()
    );
    let listed = call("lab-list-projects", &["w"])?;
    assert!(listed.status.success());
    assert!(
        String::from_utf8_lossy(&listed.stdout)
            .contains(r#"project=p workspace=w retired=true name="Investigación Intel""#)
    );
    assert!(call("check", &[])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_restore_audit_rejects_stale_and_does_not_authorize()
-> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let authority = tempfile::tempdir()?;
    let candidate = tempfile::tempdir()?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    for dir in [&authority, &candidate] {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        assert!(
            Command::new(exe)
                .arg("init")
                .arg(dir.path())
                .status()?
                .success()
        );
        assert!(
            Command::new(exe)
                .arg("bind-local-owner")
                .arg(dir.path())
                .arg("alice")
                .status()?
                .success()
        );
        assert!(
            Command::new(exe)
                .arg("lab-create-chat")
                .arg(dir.path())
                .arg("chat")
                .status()?
                .success()
        );
    }
    let audit = || {
        Command::new(exe)
            .arg("lab-audit-restore")
            .arg(authority.path())
            .arg(candidate.path())
            .output()
    };
    let clean = audit()?;
    assert!(clean.status.success());
    assert!(
        String::from_utf8(clean.stdout)?.contains("metadata_clear=true restore_authorized=false")
    );
    assert!(
        Command::new(exe)
            .arg("lab-delete-chat")
            .arg(authority.path())
            .args(["chat", "--confirm"])
            .status()?
            .success()
    );
    let stale = audit()?;
    assert!(!stale.status.success());
    assert!(String::from_utf8(stale.stdout)?.contains("missing_terminal=1"));
    assert!(
        !Command::new(exe)
            .arg("lab-audit-restore")
            .arg(authority.path())
            .arg(authority.path())
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn bootstrap_creates_once_then_preserves_the_store() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let command = |name| Command::new(exe).arg(name).arg(dir.path()).output();
    assert!(!command("status")?.status.success());
    assert!(!dir.path().join("state.sqlite3").exists());

    for expected in ["created", "opened"] {
        let out = command("bootstrap")?;
        assert!(
            out.status.success(),
            "bootstrap failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!(
                "storage={expected} schema={}",
                ai_persistence::CURRENT_SCHEMA_VERSION
            )
        );
    }
    assert!(!command("init")?.status.success());
    assert!(command("check")?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn provider_session_inspection_does_not_print_provider_handles()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_domain::{ConversationId, OwnerId, SessionId};
    use ai_persistence::{
        BillingKind, CapabilityDraft, Instance, ProviderAccountDraft, ProviderKind,
    };
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let uid = ai_ipc::linux::local_uid()?;
    let chat = ConversationId::parse("chat")?;
    let saved = SessionId::parse("saved")?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(uid, &OwnerId::parse("local")?).await?;
    db.create_conversation(uid, &chat, 100).await?;
    db.create_session(uid, &saved, &chat, 101).await?;
    let account = db
        .record_provider_account(
            uid,
            &ProviderAccountDraft {
                id: "sensitive-account".into(),
                provider: ProviderKind::Codex,
                billing: BillingKind::Subscription,
                vault_ref: Some("sensitive-vault".into()),
            },
            0,
            102,
        )
        .await?;
    db.append_provider_capability(
        uid,
        &account,
        0,
        &CapabilityDraft {
            hash: [1; 32],
            adapter_version: "sample".into(),
            expires_ms: None,
        },
        103,
    )
    .await?;
    db.bind_provider_session(uid, &saved, &account, 1, "sensitive-thread", 104)
        .await?;
    db.close().await;

    let call = |cmd: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    for (cmd, args) in [
        ("lab-provider-session", &["saved"][..]),
        ("lab-list-provider-sessions", &[][..]),
    ] {
        let out = call(cmd, args)?;
        assert!(out.status.success());
        let shown = String::from_utf8(out.stdout)?;
        assert_eq!(
            shown.trim(),
            "session=saved provider=codex state=saved metadata_only=true"
        );
        assert!(!shown.contains("sensitive-"));
    }
    assert!(call("lab-close-session", &["saved"])?.status.success());
    let out = call("lab-provider-session", &["saved"])?;
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout)?.contains("state=session_closed"));
    assert_eq!(
        String::from_utf8(call("lab-provider-session", &["missing"])?.stdout)?.trim(),
        "binding=none"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_project_preferences_save_both_keys_and_show_sources() -> io::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let call = |cmd: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("bootstrap", &[])?.status.success());
    assert!(call("bind-local-owner", &["local"])?.status.success());
    assert!(call("lab-create-workspace", &["w"])?.status.success());
    assert!(call("lab-create-project", &["p", "w"])?.status.success());
    assert!(
        call("lab-apply-preferences", &["global", "global", "dark", "en"])?
            .status
            .success()
    );
    assert!(
        !call(
            "lab-apply-preferences",
            &["project", "p", "light", "invalid"]
        )?
        .status
        .success()
    );
    let inherited = call("lab-preferences", &["project", "p"])?;
    assert!(inherited.status.success());
    assert!(
        String::from_utf8_lossy(&inherited.stdout).contains("theme value=dark source_kind=global")
    );
    let written = call("lab-apply-preferences", &["project", "p", "system", "es"])?;
    assert!(written.status.success());
    let saved = call("lab-preferences", &["project", "p"])?;
    assert!(saved.status.success());
    assert_eq!(written.stdout, saved.stdout);
    assert!(
        String::from_utf8_lossy(&saved.stdout).contains("theme value=system source_kind=project")
    );
    let cleared = call(
        "lab-apply-preferences",
        &["project", "p", "inherit", "keep"],
    )?;
    assert!(cleared.status.success());
    let text = String::from_utf8_lossy(&cleared.stdout);
    assert!(text.contains("theme value=dark source_kind=global"));
    assert!(text.contains("language value=es source_kind=project"));
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn offline_inventory_recovers_models_and_attachment_metadata()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_domain::{OwnerId, WorkspaceId};
    use ai_persistence::{
        AttachmentDraft, AttachmentMedia, CasPhysicalLimits, GgufImportDraft, Instance,
        PreferenceScope, ScheduleArtifact, VerifiedBlob,
    };
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let uid = ai_ipc::linux::local_uid()?;
    let workspace = WorkspaceId::parse("w")?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(uid, &OwnerId::parse("local")?).await?;
    db.create_workspace(uid, &workspace).await?;
    let limits = CasPhysicalLimits {
        max_blob_bytes: 4096,
        max_committed_bytes: 16384,
        max_entries: 16,
    };
    let mut gguf = b"GGUF".to_vec();
    gguf.extend_from_slice(&3u32.to_le_bytes());
    gguf.extend_from_slice(&1u64.to_le_bytes());
    gguf.extend_from_slice(&0u64.to_le_bytes());
    gguf.push(0);
    db.import_gguf_revision(
        uid,
        &GgufImportDraft {
            model_id: "fixture".into(),
            expected_revision: 0,
            weights_ref: "opaque-weights".into(),
            manifest_ref: "opaque-manifest".into(),
            weights: VerifiedBlob {
                hash: [
                    0x7f, 0xb1, 0xf5, 0x38, 0xac, 0xca, 0xf1, 0xe6, 0x13, 0x57, 0xcd, 0x83, 0xa1,
                    0x17, 0x38, 0x90, 0xc7, 0xdf, 0x45, 0x03, 0x45, 0x76, 0xcc, 0xa6, 0x6a, 0x72,
                    0xc0, 0x61, 0x6b, 0xa8, 0x52, 0xe5,
                ],
                bytes: gguf.len() as u64,
            },
            metadata_budget: 1024,
        },
        100,
        limits,
        gguf.as_slice(),
        |_| true,
    )
    .await?;
    let bytes = b"not displayed";
    db.import_attachment(
        uid,
        &PreferenceScope::Workspace(workspace),
        &AttachmentDraft {
            id: "sample".into(),
            media: AttachmentMedia::Text,
            bytes: bytes.len() as u64,
            content: ScheduleArtifact {
                id: "opaque-body".into(),
                hash: [
                    0x11, 0x01, 0x9e, 0xde, 0x52, 0x4d, 0xe9, 0x89, 0x16, 0xa8, 0x14, 0x09, 0x8e,
                    0x0e, 0xa4, 0x06, 0xb5, 0xdb, 0x99, 0x71, 0x88, 0x12, 0xcd, 0x91, 0x5c, 0x63,
                    0x47, 0xe2, 0xff, 0x0b, 0x66, 0xab,
                ],
            },
        },
        101,
        limits,
        &bytes[..],
        |_| true,
    )
    .await?;
    db.close().await;

    let call = |cmd: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    let models = call("lab-list-installed-models", &[])?;
    assert!(models.status.success());
    assert_eq!(
        String::from_utf8(models.stdout)?.trim(),
        "model=fixture revision=1 weights_bytes=25 metadata_only=true"
    );
    let empty = call("lab-list-installed-models", &["fixture", "1"])?;
    assert!(empty.status.success());
    assert!(empty.stdout.is_empty());
    let attachments = call("lab-list-attachment-refs", &["workspace", "w"])?;
    assert!(attachments.status.success());
    assert_eq!(
        String::from_utf8(attachments.stdout)?.trim(),
        "attachment=sample media=text bytes=13 revoked=false metadata_only=true"
    );
    assert!(
        !call("lab-list-attachment-refs", &["workspace", "unrelated"])?
            .status
            .success()
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn offline_restore_content_outputs_counts_and_refuses_resurrection()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_domain::OwnerId;
    use ai_persistence::{BlobMetadata, CasNamespace, CasObject, Instance, PreferenceScope};
    use std::{fs, os::unix::fs::PermissionsExt};

    let authority = tempfile::tempdir()?;
    let candidate = tempfile::tempdir()?;
    let uid = ai_ipc::linux::local_uid()?;
    let owner = OwnerId::parse("private-owner-test")?;
    let object = CasObject {
        namespace: CasNamespace::Artifact,
        id: "private-reference-test".into(),
    };
    let blob = BlobMetadata {
        hash: [7; 32],
        bytes: 42,
        committed_ms: 10,
    };
    let scope = PreferenceScope::Global;
    for dir in [&authority, &candidate] {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mut db = Instance::initialize(dir.path()).await?;
        db.bind_local_owner(uid, &owner).await?;
        db.record_cas_reference(uid, &scope, &object, blob, 11, false)
            .await?;
        db.close().await;
    }
    let audit = || {
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("lab-audit-restore-content")
            .arg(authority.path())
            .arg(candidate.path())
            .output()
    };
    let clean = audit()?;
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    assert!(
        String::from_utf8(clean.stdout)?.contains("metadata_clear=true restore_authorized=false")
    );
    let mut db = Instance::open(authority.path()).await?;
    db.tombstone_cas_reference(uid, &scope, &object, blob.hash, 12)
        .await?;
    db.close().await;
    let stale = audit()?;
    assert!(!stale.status.success());
    let stdout = String::from_utf8(stale.stdout)?;
    assert!(stdout.contains("resurrected=1"));
    assert!(stdout.contains("metadata_clear=false restore_authorized=false"));
    assert!(!stdout.contains(&object.id));
    assert!(!stdout.contains(owner.as_str()));
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn backup_content_preflight_cli_does_not_export_or_hide_missing_blobs()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_domain::OwnerId;
    use ai_persistence::{BlobMetadata, CasNamespace, CasObject, Instance, PreferenceScope};
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let uid = ai_ipc::linux::local_uid()?;
    let owner = OwnerId::parse("test-private-owner")?;
    let id = "test-private-reference";
    let args = ["16", "4096"];
    let command = || {
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("lab-backup-content-preflight")
            .arg(dir.path())
            .args(args)
            .output()
    };
    let store = Instance::initialize(dir.path()).await?;
    store.bind_local_owner(uid, &owner).await?;
    store.close().await;
    let empty = command()?;
    assert!(
        empty.status.success(),
        "{}",
        String::from_utf8_lossy(&empty.stderr)
    );
    assert!(
        String::from_utf8(empty.stdout)?
            .contains("all_candidates_verified=true backup_authorized=false")
    );
    let mut store = Instance::open(dir.path()).await?;
    store
        .record_cas_reference(
            uid,
            &PreferenceScope::Global,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: id.into(),
            },
            BlobMetadata {
                hash: [7; 32],
                bytes: 42,
                committed_ms: 10,
            },
            11,
            false,
        )
        .await?;
    store.close().await;
    let missing = command()?;
    assert!(!missing.status.success());
    let stdout = String::from_utf8(missing.stdout)?;
    assert!(stdout.contains("candidate_refs=1"));
    assert!(stdout.contains("missing_blobs=1"));
    assert!(stdout.contains("backup_authorized=false"));
    assert!(!stdout.contains(id));
    assert!(!stdout.contains(owner.as_str()));
    assert!(!dir.path().join("cas-v1").exists());
    Ok(())
}
