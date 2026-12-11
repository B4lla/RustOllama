#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]
use ai_runtime_llamacpp::{
    distributed::{Backend, DeviceReceipt, LayerRange, Limits, LinkReceipt, Placement, Workload},
    placement_profile::{Mode, Profile},
    rpc_journal::Journal,
    rpc_supervisor::{DataGrant, Fence, Participant, Policy, RunId, Spec},
};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai-daemon"));
    cmd.arg(args[0]).arg(root).args(&args[1..]);
    cmd
}

fn private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn init() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir_in("/tmp")?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    assert!(command(dir.path(), &["init"]).output()?.status.success());
    Ok(dir)
}

fn bind(root: &Path) -> io::Result<()> {
    assert!(
        command(root, &["bind-local-owner", "local-owner"])
            .output()?
            .status
            .success()
    );
    Ok(())
}

fn workload() -> Workload {
    Workload {
        model: [1; 32],
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        configuration: [4; 32],
        layer_count: 4,
    }
}

fn put(root: &Path, name: &str, profile: &Profile) -> io::Result<Output> {
    let mut child = command(root, &["lab-set-rpc-profile", name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let data = serde_json::to_vec(profile).map_err(io::Error::other)?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?
        .write_all(&data)?;
    child.wait_with_output()
}

#[test]
fn profiles_are_owner_bound_private_and_persist_across_invocations() -> io::Result<()> {
    let dir = init()?;
    let root = dir.path();
    let profile = Profile {
        version: 1,
        workload: workload(),
        coordinator: 1,
        allowed_devices: vec![1],
        mode: Mode::LocalOnly,
    };
    assert!(!put(root, "default", &profile)?.status.success());
    bind(root)?;
    assert!(put(root, "default", &profile)?.status.success());
    let path = root.join("rpc-profiles/default.json");
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
    let read = command(root, &["lab-get-rpc-profile", "default"]).output()?;
    assert!(read.status.success());
    assert_eq!(
        serde_json::from_slice::<Profile>(&read.stdout).map_err(io::Error::other)?,
        profile
    );
    let mut invalid = profile.clone();
    invalid.allowed_devices.push(1);
    assert!(!put(root, "default", &invalid)?.status.success());
    assert_eq!(Profile::load(&path).unwrap(), profile);
    assert!(!put(root, "../escape", &profile)?.status.success());
    let link = root.join("rpc-profiles/link.json");
    symlink(&path, &link)?;
    assert!(!put(root, "link", &profile)?.status.success());
    assert!(
        !command(root, &["lab-get-rpc-profile", "link"])
            .output()?
            .status
            .success()
    );
    assert!(
        !command(root, &["lab-clear-rpc-profile", "default"])
            .output()?
            .status
            .success()
    );
    assert!(path.exists());
    assert!(
        command(root, &["lab-clear-rpc-profile", "default", "--confirm"])
            .output()?
            .status
            .success()
    );
    assert!(!path.exists());
    Ok(())
}

fn spec() -> Spec {
    let id = RunId {
        incarnation: 1,
        job: 42,
    };
    let device = |id, backend| DeviceReceipt {
        id,
        node: id,
        backend,
        runtime_revision: [2; 32],
        protocol_revision: [3; 32],
        build_evidence: [5; 32],
    };
    Spec {
        id,
        workload: workload(),
        expected: Placement {
            coordinator: 1,
            devices: vec![device(1, Backend::Cpu), device(2, Backend::Cpu)],
            ranges: vec![
                LayerRange {
                    start: 0,
                    end: 2,
                    device: 1,
                },
                LayerRange {
                    start: 2,
                    end: 4,
                    device: 2,
                },
            ],
            links: vec![LinkReceipt {
                id: 12,
                remote: 2,
                route_evidence: [6; 32],
            }],
            evidence: [7; 32],
        },
        participants: (1u64..=2)
            .map(|node| Participant {
                fence: Fence {
                    run: id,
                    node,
                    peer_epoch: 1,
                    generation: 1,
                },
                reservation: [node as u8; 32],
                expires_at: 150,
                data: (node == 2).then_some(DataGrant {
                    link: 12,
                    route_evidence: [6; 32],
                    grant: [8; 32],
                    isolation_review: [9; 32],
                }),
            })
            .collect(),
        policy: Policy {
            start_deadline: 100,
            run_deadline: 200,
            heartbeat_ttl: 30,
            placement_limits: Limits {
                devices: 8,
                ranges: 16,
                links: 2,
            },
            quality_policy: [10; 32],
        },
    }
}

#[test]
fn journal_status_is_read_only_and_refuses_live_or_mismatched_run() -> io::Result<()> {
    let dir = init()?;
    let root = dir.path();
    bind(root)?;
    let runs = root.join("rpc-runs");
    private_directory(&runs)?;
    let run = runs.join("1-42");
    private_directory(&run)?;
    let journal = Journal::begin(&run, spec(), 10).unwrap();
    let status = |job| command(root, &["lab-rpc-status", "1", job]).output();
    assert!(!status("42")?.status.success());
    drop(journal);
    let record = fs::read(run.join("rpc-journal.json"))?;
    let output = status("42")?;
    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("phase=Preparing end=None pending_release=2 read_only=true")
    );
    assert_eq!(fs::read(run.join("rpc-journal.json"))?, record);
    fs::rename(&run, runs.join("1-43"))?;
    assert!(!status("43")?.status.success());
    Ok(())
}
