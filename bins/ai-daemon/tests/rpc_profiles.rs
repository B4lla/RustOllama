#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]
use ai_runtime_llamacpp::{
    distributed::{Backend, DeviceReceipt, LayerRange, Limits, LinkReceipt, Placement, Workload},
    placement_profile::{Mode, Profile},
    placement_search::{Budget, DeviceCost, LayerCost, Policy as SearchPolicy},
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

fn invoke_json(root: &Path, args: &[&str], data: &serde_json::Value) -> io::Result<Output> {
    let mut child = command(root, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?
        .write_all(&serde_json::to_vec(data).map_err(io::Error::other)?)?;
    child.wait_with_output()
}

#[test]
fn catalogue_and_preview_use_saved_profile_without_authority() -> io::Result<()> {
    let dir = init()?;
    let root = dir.path();
    bind(root)?;
    let list = || command(root, &["lab-list-rpc-profiles"]).output();
    assert_eq!(list()?.stdout, b"[]\n");
    let profile = Profile {
        version: 1,
        workload: workload(),
        coordinator: 1,
        allowed_devices: vec![1],
        mode: Mode::LocalOnly,
    };
    assert!(put(root, "z", &profile)?.status.success());
    assert!(put(root, "a", &profile)?.status.success());
    assert_eq!(list()?.stdout, b"[\"a\",\"z\"]\n");
    let device = DeviceCost {
        id: 1,
        node: 1,
        backend: Backend::Cpu,
        pool: 1,
        workload: workload(),
        build_evidence: [5; 32],
        calibration: [6; 32],
        observed_at: 100,
        fixed_bytes: 10,
        layers: vec![
            LayerCost {
                weights: 20,
                kv: 5,
                scratch: 5,
                predicted_prefill_us: 2,
                predicted_decode_us: 4,
            };
            4
        ],
    };
    let budget = Budget {
        pool: 1,
        node: 1,
        available_bytes: 130,
        evidence: [7; 32],
        observed_at: 100,
    };
    let policy = SearchPolicy {
        coordinator: 1,
        now: 100,
        max_age: 10,
        max_devices: 1,
        max_nodes: 1,
        evaluation_budget: 10,
        top_k: 1,
    };
    let mut snapshot = serde_json::json!({
        "workload": workload(),
        "devices": [device],
        "budgets": [budget],
        "routes": [],
        "overhead": [],
        "policy": policy,
    });
    let args = ["lab-preview-rpc-profile", "a"];
    let result = invoke_json(root, &args, &snapshot)?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let preview: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(preview["authority"], "none");
    assert_eq!(preview["execution_enabled"], false);
    assert_eq!(preview["kind"], "local");
    assert_eq!(preview["candidate"]["pools"], serde_json::json!([[1, 130]]));
    snapshot["budgets"][0]["available_bytes"] = serde_json::json!(129);
    assert!(!invoke_json(root, &args, &snapshot)?.status.success());
    snapshot["budgets"][0]["available_bytes"] = serde_json::json!(130);
    snapshot["policy"]["evaluation_budget"] = serde_json::json!(100_001);
    assert!(!invoke_json(root, &args, &snapshot)?.status.success());
    assert_eq!(
        Profile::load(&root.join("rpc-profiles/a.json")).unwrap(),
        profile
    );
    assert!(!root.join("rpc-runs").exists());
    symlink(
        root.join("rpc-profiles/a.json"),
        root.join("rpc-profiles/link.json"),
    )?;
    assert!(!list()?.status.success());
    Ok(())
}

#[test]
fn recovery_queue_reports_unreleased_runs_and_fails_on_uncertainty() -> io::Result<()> {
    let dir = init()?;
    let root = dir.path();
    bind(root)?;
    let queue = || command(root, &["lab-rpc-recovery-queue"]).output();
    let empty: serde_json::Value =
        serde_json::from_slice(&queue()?.stdout).map_err(io::Error::other)?;
    assert_eq!(empty["admission_blocked"], false);
    let runs = root.join("rpc-runs");
    private_directory(&runs)?;
    let run = runs.join("1-42");
    private_directory(&run)?;
    let journal = Journal::begin(&run, spec(), 10).unwrap();
    assert!(!queue()?.status.success());
    drop(journal);
    let before = fs::read(run.join("rpc-journal.json"))?;
    let result = queue()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["admission_blocked"], true);
    assert_eq!(report["entries"][0]["pending_release"], 2);
    assert_eq!(report["entries"][0]["job"], 42);
    assert_eq!(fs::read(run.join("rpc-journal.json"))?, before);
    fs::rename(&run, runs.join("1-43"))?;
    assert!(!queue()?.status.success());
    Ok(())
}

#[test]
fn incomplete_reservation_is_visible_and_never_reported_as_released() -> io::Result<()> {
    use ai_runtime_llamacpp::{rpc_admission::NodeAllocation, rpc_store::ReservationIntent};
    let dir = init()?;
    let root = dir.path();
    bind(root)?;
    let runs = root.join("rpc-runs");
    private_directory(&runs)?;
    let path = runs.join("1-42");
    private_directory(&path)?;
    let intent = ReservationIntent {
        version: 1,
        id: RunId {
            incarnation: 1,
            job: 42,
        },
        review: [20; 32],
        allocations: (1u64..=2)
            .map(|node| NodeAllocation {
                node,
                peer_epoch: 1,
                peer_evidence: [5; 32],
                pools: vec![(node, 190)],
            })
            .collect(),
    };
    let marker = path.join("reservation-intent.json");
    fs::write(
        &marker,
        serde_json::to_vec(&intent).map_err(io::Error::other)?,
    )?;
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))?;
    let queue = || command(root, &["lab-rpc-recovery-queue"]).output();
    let result = queue()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["admission_blocked"], true);
    assert_eq!(report["entries"][0]["phase"], "PendingReservation");
    assert_eq!(report["entries"][0]["pending_release"], 2);
    assert!(report["entries"][0]["revision"].is_null());
    let inspect = command(root, &["lab-rpc-reservation-intent", "1", "42"]).output()?;
    assert!(inspect.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).map_err(io::Error::other)?;
    assert_eq!(report["reservation_confirmed"], false);
    assert_eq!(report["intent"]["allocations"][0]["pools"][0][1], 190);
    assert!(!path.join("rpc-journal.json").exists());
    fs::write(&marker, b"invalid")?;
    assert!(!queue()?.status.success());
    Ok(())
}

#[test]
fn schedule_inventory_reports_pending_and_released_without_mutation() -> io::Result<()> {
    use ai_runtime_llamacpp::{
        rpc_admission::NodeAllocation,
        rpc_store::{ReleasedAllocation, ReservationIntent, ReservationRelease, ScheduleBinding},
    };
    let dir = init()?;
    let root = dir.path();
    let history = || command(root, &["lab-rpc-schedule-history"]).output();
    assert!(!history()?.status.success());
    bind(root)?;
    let result = history()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["entries"], serde_json::json!([]));
    assert!(!root.join("rpc-runs").exists());
    let runs = root.join("rpc-runs");
    private_directory(&runs)?;
    let path = runs.join("1-42");
    private_directory(&path)?;
    let id = RunId {
        incarnation: 1,
        job: 42,
    };
    let intent = ReservationIntent {
        version: 1,
        id,
        review: [20; 32],
        allocations: (1u64..=2)
            .map(|node| NodeAllocation {
                node,
                peer_epoch: 1,
                peer_evidence: [5; 32],
                pools: vec![(node, 190)],
            })
            .collect(),
    };
    let binding = ScheduleBinding {
        version: 1,
        id,
        review: intent.review,
        scope: [21; 32],
        job: "schedule-a".to_owned(),
        due_ms: 100,
        attempt: 1,
        worker: "worker-a".to_owned(),
        revision: [22; 32],
        policy: [23; 32],
        model: [24; 32],
    };
    let write = |name: &str, data: Vec<u8>| -> io::Result<()> {
        let file = path.join(name);
        fs::write(&file, data)?;
        fs::set_permissions(file, fs::Permissions::from_mode(0o600))
    };
    write(
        "reservation-intent.json",
        serde_json::to_vec(&intent).map_err(io::Error::other)?,
    )?;
    let bytes = serde_json::to_vec(&binding).map_err(io::Error::other)?;
    write("schedule-binding.json", bytes.clone())?;
    let result = history()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["read_only"], true);
    assert_eq!(report["execution_enabled"], false);
    assert_eq!(report["entries"][0]["binding"]["job"], "schedule-a");
    assert!(report["entries"][0]["outcome"].is_null());
    let release = ReservationRelease {
        version: 1,
        id,
        review: intent.review,
        released: intent
            .allocations
            .iter()
            .map(|allocation| ReleasedAllocation {
                allocation: allocation.clone(),
                reservation_absence: [51; 32],
                grant_absence: [52; 32],
                acquisition_fenced: [53; 32],
            })
            .collect(),
    };
    write(
        "reservation-release.json",
        serde_json::to_vec(&release).map_err(io::Error::other)?,
    )?;
    let result = history()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["entries"][0]["outcome"], "Failed");
    assert_eq!(fs::read(path.join("schedule-binding.json"))?, bytes);
    assert!(!path.join("rpc-journal.json").exists());
    write("schedule-binding.json", b"invalid".to_vec())?;
    assert!(!history()?.status.success());
    assert!(
        !command(root, &["lab-rpc-recovery-queue"])
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn quarantine_requires_confirmation_and_never_fabricates_release() -> io::Result<()> {
    let dir = init()?;
    let root = dir.path();
    bind(root)?;
    let runs = root.join("rpc-runs");
    private_directory(&runs)?;
    let run = runs.join("1-42");
    private_directory(&run)?;
    drop(Journal::begin(&run, spec(), 10).unwrap());
    let before = fs::read(run.join("rpc-journal.json"))?;
    let args = ["lab-rpc-quarantine", "1", "42"];
    assert!(!command(root, &args).output()?.status.success());
    assert_eq!(fs::read(run.join("rpc-journal.json"))?, before);
    let result = command(root, &["lab-rpc-quarantine", "1", "42", "--confirm"]).output()?;
    assert!(result.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).map_err(io::Error::other)?;
    assert_eq!(report["physical_dispatch"], false);
    assert_eq!(report["released"], false);
    assert_eq!(report["pending_stop_requests"], 2);
    let (_, view) = ai_runtime_llamacpp::rpc_journal::inspect(&run).unwrap();
    assert_eq!(
        view.phase,
        ai_runtime_llamacpp::rpc_supervisor::Phase::Stopping
    );
    Ok(())
}
