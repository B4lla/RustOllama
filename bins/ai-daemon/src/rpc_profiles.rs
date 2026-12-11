//! Owner-bound offline placement preferences and journal diagnostics.
//! No command here reserves resources, opens a remote session or starts inference.
use ai_persistence::Instance;
use ai_runtime_llamacpp::{
    placement_profile::{MAX_PROFILE_BYTES, Profile},
    rpc_journal,
    rpc_recovery::{self, RecoveryHost, StopRequest},
    rpc_store,
    rpc_supervisor::{NodeState, Phase, RunId},
};
use serde::Serialize;
use std::{
    ffi::OsString,
    fs::{self, DirBuilder},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

fn invalid() -> io::Error {
    io::Error::other("invalid RPC profile or private path")
}

fn name(raw: &OsString) -> io::Result<&str> {
    let value = raw.to_str().ok_or_else(invalid)?;
    if value.is_empty()
        || value.len() > 48
        || !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(invalid());
    }
    Ok(value)
}

fn private_subdir(root: &Path, component: &str, create: bool) -> io::Result<PathBuf> {
    let path = root.join(component);
    if create {
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    ai_ipc::linux::checked_directory(&path).map_err(|_| invalid())
}

fn regular_profile(path: &Path, uid: u32) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.uid() == uid && meta.mode() & 0o077 == 0 => Ok(true),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn read_profile() -> io::Result<Profile> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(invalid());
    }
    let profile: Profile = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    profile.validate().map_err(|_| invalid())?;
    Ok(profile)
}

fn profile_command(command: &str, root: &Path, raw_name: &OsString, uid: u32) -> io::Result<()> {
    let name = name(raw_name)?;
    let incoming = if command == "lab-set-rpc-profile" {
        Some(read_profile()?)
    } else {
        None
    };
    let folder = private_subdir(root, "rpc-profiles", incoming.is_some())?;
    let path = folder.join(format!("{name}.json"));
    let exists = regular_profile(&path, uid)?;
    if let Some(profile) = incoming {
        profile.save(&path).map_err(|_| invalid())?;
        println!("saved={name} authority=none");
    } else if !exists {
        return Err(io::Error::new(io::ErrorKind::NotFound, "profile not found"));
    } else if command == "lab-preview-rpc-profile" {
        let profile = Profile::load(&path).map_err(|_| invalid())?;
        crate::rpc_preview::run(&profile)?;
    } else if command == "lab-get-rpc-profile" {
        let profile = Profile::load(&path).map_err(|_| invalid())?;
        println!(
            "{}",
            serde_json::to_string(&profile).map_err(|_| invalid())?
        );
    } else {
        fs::remove_file(&path)?;
        println!("removed={name}");
    }
    Ok(())
}

const MAX_PROFILE_ENTRIES: usize = 256;

fn list_profiles(root: &Path, uid: u32) -> io::Result<()> {
    let path = root.join("rpc-profiles");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("[]");
            return Ok(());
        }
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    let folder = private_subdir(root, "rpc-profiles", false)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if names.len() >= MAX_PROFILE_ENTRIES {
            return Err(invalid());
        }
        let path = entry.path();
        if path.extension().and_then(|v| v.to_str()) != Some("json")
            || !regular_profile(&path, uid)?
        {
            return Err(invalid());
        }
        let raw = path.file_stem().ok_or_else(invalid)?.to_os_string();
        let value = name(&raw)?;
        Profile::load(&path).map_err(|_| invalid())?;
        names.push(value.to_owned());
    }
    names.sort();
    println!("{}", serde_json::to_string(&names).map_err(|_| invalid())?);
    Ok(())
}

fn journal_status(root: &Path, incarnation: &OsString, job: &OsString) -> io::Result<()> {
    let id = RunId {
        incarnation: crate::parse_number(incarnation).map_err(|_| invalid())?,
        job: crate::parse_number(job).map_err(|_| invalid())?,
    };
    if id.incarnation == 0 || id.job == 0 {
        return Err(invalid());
    }
    let folder = private_subdir(root, "rpc-runs", false)?;
    let run = private_subdir(&folder, &format!("{}-{}", id.incarnation, id.job), false)?;
    let (revision, view) = rpc_journal::inspect(&run)
        .map_err(|_| io::Error::other("RPC journal unavailable, busy or invalid"))?;
    if view.id != id {
        return Err(invalid());
    }
    let pending = view
        .nodes
        .iter()
        .filter(|node| node.state != NodeState::Absent)
        .count();
    println!(
        "incarnation={} job={} revision={} phase={:?} end={:?} pending_release={} read_only=true",
        id.incarnation, id.job, revision, view.phase, view.end, pending
    );
    Ok(())
}

const MAX_RUN_ENTRIES: usize = rpc_store::MAX_RUNS;

#[derive(Serialize)]
struct RecoveryEntry {
    incarnation: u64,
    job: u64,
    revision: Option<u64>,
    phase: String,
    pending_release: usize,
}

#[derive(Serialize)]
struct RecoveryQueue {
    read_only: bool,
    admission_blocked: bool,
    entries: Vec<RecoveryEntry>,
    capacity_exhausted: bool,
}

fn run_id(component: &OsString) -> io::Result<RunId> {
    let value = component.to_str().ok_or_else(invalid)?;
    let (a, b) = value.split_once('-').ok_or_else(invalid)?;
    let incarnation: u64 = a.parse().map_err(|_| invalid())?;
    let job: u64 = b.parse().map_err(|_| invalid())?;
    if incarnation == 0 || job == 0 || format!("{incarnation}-{job}") != value {
        return Err(invalid());
    }
    Ok(RunId { incarnation, job })
}

fn recovery_queue(root: &Path) -> io::Result<RecoveryQueue> {
    let mut queue = RecoveryQueue {
        read_only: true,
        admission_blocked: false,
        entries: Vec::new(),
        capacity_exhausted: false,
    };
    match fs::symlink_metadata(root.join("rpc-runs")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(queue),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    let folder = private_subdir(root, "rpc-runs", false)?;
    for (index, entry) in fs::read_dir(&folder)?.enumerate() {
        if index >= MAX_RUN_ENTRIES {
            return Err(invalid());
        }
        queue.capacity_exhausted = index + 1 == MAX_RUN_ENTRIES;
        let entry = entry?;
        let id = run_id(&entry.file_name())?;
        let component = format!("{}-{}", id.incarnation, id.job);
        let path = private_subdir(&folder, &component, false)?;
        rpc_store::inspect_schedule(&path, id).map_err(|_| invalid())?;
        if rpc_store::inspect_release(&path, id)
            .map_err(|_| invalid())?
            .is_some()
        {
            continue;
        }
        let (revision, view) = match rpc_journal::inspect(&path) {
            Ok(value) => value,
            Err(rpc_journal::Error::Missing) => {
                let intent = rpc_store::inspect_intent(&path, id)
                    .map_err(|_| io::Error::other("RPC reservation intent unavailable"))?;
                queue.entries.push(RecoveryEntry {
                    incarnation: id.incarnation,
                    job: id.job,
                    revision: None,
                    phase: "PendingReservation".to_owned(),
                    pending_release: intent.allocations.len(),
                });
                continue;
            }
            Err(_) => {
                return Err(io::Error::other(
                    "RPC recovery inventory unavailable or busy",
                ));
            }
        };
        if view.id != id {
            return Err(invalid());
        }
        let pending_release = view
            .nodes
            .iter()
            .filter(|node| node.state != NodeState::Absent)
            .count();
        if view.phase == Phase::Terminal && pending_release == 0 {
            continue;
        }
        queue.entries.push(RecoveryEntry {
            incarnation: id.incarnation,
            job: id.job,
            revision: Some(revision),
            phase: format!("{:?}", view.phase),
            pending_release,
        });
    }
    queue
        .entries
        .sort_by_key(|entry| (entry.incarnation, entry.job));
    queue.admission_blocked = queue.capacity_exhausted || !queue.entries.is_empty();
    Ok(queue)
}

fn print_recovery_queue(root: &Path) -> io::Result<()> {
    let queue = recovery_queue(root)?;
    println!("{}", serde_json::to_string(&queue).map_err(|_| invalid())?);
    Ok(())
}

/// Offline quarantine never claims physical absence. This adapter does not
/// send commands; an authenticated transport adapter must do that later.
struct QuarantineOnly;

impl RecoveryHost for QuarantineOnly {
    fn stop(&mut self, _: StopRequest) -> Option<ai_runtime_llamacpp::rpc_supervisor::Absence> {
        None
    }

    fn reconcile_acquisition(
        &mut self,
        _: &rpc_store::ReservationIntent,
    ) -> Option<rpc_store::ReservationRelease> {
        None
    }
}

fn quarantine(root: &Path, incarnation: &OsString, job: &OsString) -> io::Result<()> {
    let id = RunId {
        incarnation: crate::parse_number(incarnation).map_err(|_| invalid())?,
        job: crate::parse_number(job).map_err(|_| invalid())?,
    };
    if id.incarnation == 0 || id.job == 0 {
        return Err(invalid());
    }
    let folder = private_subdir(root, "rpc-runs", false)?;
    private_subdir(&folder, &format!("{}-{}", id.incarnation, id.job), false)?;
    let mut store = rpc_store::RunStore::open(root).map_err(|_| invalid())?;
    // Recovery clamps to the journal's saved monotonic clock floor.
    let report = rpc_recovery::step(&mut store, id, 0, &mut QuarantineOnly)
        .map_err(|_| io::Error::other("RPC quarantine unavailable or invalid"))?;
    println!(
        "{}",
        serde_json::json!({
            "incarnation": id.incarnation,
            "job": id.job,
            "released": report.released,
            "pending_stop_requests": report.stop_requests,
            "physical_dispatch": false,
            "execution_enabled": false,
        })
    );
    Ok(())
}

fn print_schedule_history(root: &Path) -> io::Result<()> {
    // All paths are under the already authenticated local-owner instance.
    // The existing Instance lease serializes cooperating daemon writers.
    let runs = root.join("rpc-runs");
    match fs::symlink_metadata(&runs) {
        Ok(_) => {
            private_subdir(root, "rpc-runs", false)?;
            for (index, entry) in fs::read_dir(&runs)?.enumerate() {
                if index >= MAX_RUN_ENTRIES {
                    return Err(invalid());
                }
                let id = run_id(&entry?.file_name())?;
                private_subdir(&runs, &format!("{}-{}", id.incarnation, id.job), false)?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let entries = rpc_store::schedule_history(&runs)
        .map_err(|_| io::Error::other("RPC schedule inventory unavailable or invalid"))?;
    println!(
        "{}",
        serde_json::json!({
            "read_only": true,
            "execution_enabled": false,
            "entries": entries,
        })
    );
    Ok(())
}

fn print_reservation_intent(root: &Path, incarnation: &OsString, job: &OsString) -> io::Result<()> {
    let id = RunId {
        incarnation: crate::parse_number(incarnation).map_err(|_| invalid())?,
        job: crate::parse_number(job).map_err(|_| invalid())?,
    };
    if id.incarnation == 0 || id.job == 0 {
        return Err(invalid());
    }
    let folder = private_subdir(root, "rpc-runs", false)?;
    let path = private_subdir(&folder, &format!("{}-{}", id.incarnation, id.job), false)?;
    let intent = rpc_store::inspect_intent(&path, id).map_err(|_| invalid())?;
    println!(
        "{}",
        serde_json::json!({
            "read_only": true,
            "authority": "none",
            "reservation_confirmed": false,
            "intent": intent,
        })
    );
    Ok(())
}

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, root, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    match (command, rest) {
        ("lab-set-rpc-profile" | "lab-get-rpc-profile" | "lab-preview-rpc-profile", [_]) => {}
        ("lab-list-rpc-profiles" | "lab-rpc-recovery-queue" | "lab-rpc-schedule-history", []) => {}
        ("lab-clear-rpc-profile", [_, confirm]) if confirm == "--confirm" => {}
        ("lab-rpc-status" | "lab-rpc-reservation-intent", [_, _]) => {}
        ("lab-rpc-quarantine", [_, _, confirm]) if confirm == "--confirm" => {}
        _ => return Ok(false),
    }
    let root = ai_ipc::linux::checked_directory(Path::new(root))?;
    let uid = ai_ipc::linux::local_uid()?;
    // The existing exclusive instance lease serializes cooperating daemon writers.
    let db = Instance::open(&root).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        if db.local_owner_summary(uid).await?.is_none() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "owner not bound").into());
        }
        match (command, rest) {
            ("lab-rpc-status", [incarnation, job]) => journal_status(&root, incarnation, job)?,
            ("lab-rpc-quarantine", [incarnation, job, _]) => quarantine(&root, incarnation, job)?,
            ("lab-rpc-reservation-intent", [incarnation, job]) => {
                print_reservation_intent(&root, incarnation, job)?
            }
            ("lab-list-rpc-profiles", []) => list_profiles(&root, uid)?,
            ("lab-rpc-recovery-queue", []) => print_recovery_queue(&root)?,
            ("lab-rpc-schedule-history", []) => print_schedule_history(&root)?,
            (_, [name] | [name, _]) => profile_command(command, &root, name, uid)?,
            _ => return Err(invalid().into()),
        }
        Ok(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
