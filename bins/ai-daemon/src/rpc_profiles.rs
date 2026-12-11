//! Owner-bound offline placement preferences and journal diagnostics.
//! No command here reserves resources, opens a remote session or starts inference.
use ai_persistence::Instance;
use ai_runtime_llamacpp::{
    placement_profile::{MAX_PROFILE_BYTES, Profile},
    rpc_journal,
    rpc_supervisor::{NodeState, RunId},
};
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

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, root, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    match (command, rest) {
        ("lab-set-rpc-profile" | "lab-get-rpc-profile" | "lab-preview-rpc-profile", [_]) => {}
        ("lab-list-rpc-profiles", []) => {}
        ("lab-clear-rpc-profile", [_, confirm]) if confirm == "--confirm" => {}
        ("lab-rpc-status", [_, _]) => {}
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
            ("lab-list-rpc-profiles", []) => list_profiles(&root, uid)?,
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
