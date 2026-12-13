//! Durable local observations, NOT authenticated OS release certificates.
//! Written under scheduler root lock, no PID adoption after restart.
use super::{File, Path, PathBuf, Read, Result, digest, private_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};
const MAX: u64 = 16384;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Backend {
    Linux {
        path: PathBuf,
        dev: u64,
        ino: u64,
        parent_dev: u64,
        parent_ino: u64,
        boot_id: String,
    },
    Windows,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    attempt_id: String,
    backend: Backend,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Observation {
    NotRecorded,
    Prepared,
    Live,
    EmptyObserved,
    PriorEmptyObservation,
    Unobservable,
}
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let m = match fs::symlink_metadata(path) {
        Ok(_) => private_file(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if m.len() == 0 || m.len() > MAX {
        return Err("fence record size".into());
    }
    let mut raw = Vec::new();
    File::open(path)?.take(MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX {
        return Err("fence record changed".into());
    }
    Ok(Some(raw))
}
fn write(root: &Path, path: &Path, raw: &[u8]) -> Result<()> {
    if raw.is_empty() || raw.len() as u64 > MAX {
        return Err("fence record size".into());
    }
    let mut t = tempfile::NamedTempFile::new_in(root)?;
    t.write_all(raw)?;
    t.as_file().sync_all()?;
    t.persist_noclobber(path)
        .map_err(|_| "fence record already exists or publication failed")?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
fn paths(root: &Path, id: &str) -> Result<(PathBuf, PathBuf)> {
    digest(id)?;
    Ok((
        root.join(format!("fence-{id}.json")),
        root.join(format!("fence-{id}.empty")),
    ))
}
fn fingerprint(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}
pub(super) fn prepare(root: &Path, id: &str, backend: Backend) -> Result<()> {
    let (intent, empty) = paths(root, id)?;
    if read(&empty)?.is_some() {
        return Err("fence receipt already exists".into());
    }
    // Bounded journal, no automated deletion of audit evidence.
    let mut count = 0;
    for e in fs::read_dir(root)? {
        let e = e?;
        let n = e.file_name();
        if n.to_str()
            .is_some_and(|s| s.starts_with("fence-") && s.ends_with(".json"))
        {
            private_file(&e.path())?;
            count += 1;
            if count >= 512 {
                return Err("fence journal capacity".into());
            }
        }
    }
    write(
        root,
        &intent,
        &serde_json::to_vec(&Intent {
            version: 1,
            attempt_id: id.into(),
            backend,
        })?,
    )
}
fn load(root: &Path, id: &str) -> Result<Option<(Intent, Vec<u8>)>> {
    let (p, _) = paths(root, id)?;
    let Some(raw) = read(&p)? else {
        return Ok(None);
    };
    let intent: Intent = serde_json::from_slice(&raw).map_err(|_| "invalid fence intent")?;
    if intent.version != 1 || intent.attempt_id != id {
        return Err("fence intent mismatch".into());
    }
    Ok(Some((intent, raw)))
}
/// Called only after the actual current in-memory fence was observed empty
/// and its owned child was reaped. Does not reconcile a scheduler lease.
pub(super) fn record_empty(root: &Path, id: &str) -> Result<[u8; 32]> {
    let (_, p) = paths(root, id)?;
    let (_, raw) = load(root, id)?.ok_or("missing fence intent")?;
    let mark = fingerprint(&raw);
    write(root, &p, mark.as_bytes())?;
    if read(&p)?.as_deref() != Some(mark.as_bytes()) {
        return Err("fence receipt changed".into());
    }
    // Correlate exact intent and receipt; only the live adapter may use
    // this as an observation of its owned fence, never an old disk marker.
    Ok(Sha256::digest(serde_json::to_vec(&(
        "rustollama-live-fence-release-v1",
        id,
        mark,
    ))?)
    .into())
}
pub(super) fn observe(root: &Path, id: &str) -> Result<Observation> {
    let (_, receipt) = paths(root, id)?;
    let mark = read(&receipt)?;
    let Some((intent, raw)) = load(root, id)? else {
        if mark.is_some() {
            return Err("orphan fence receipt".into());
        }
        return Ok(Observation::NotRecorded);
    };
    if let Some(mark) = &mark {
        if mark.as_slice() != fingerprint(&raw).as_bytes() {
            return Err("fence receipt mismatch".into());
        }
    }
    match &intent.backend {
        Backend::Windows => Ok(if mark.is_some() {
            Observation::PriorEmptyObservation
        } else {
            Observation::Prepared
        }),
        Backend::Linux { .. } => {
            #[cfg(target_os = "linux")]
            match super::linux_fence::observe_record(&intent.backend, id)? {
                Some(true) => Ok(Observation::Live),
                Some(false) => Ok(Observation::EmptyObserved),
                None => Ok(if mark.is_some() {
                    Observation::PriorEmptyObservation
                } else {
                    Observation::Unobservable
                }),
            }
            #[cfg(not(target_os = "linux"))]
            {
                Ok(Observation::Unobservable)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intent_and_receipt_are_immutable_and_bound() -> Result<()> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        let id = "a".repeat(64);
        let other = "b".repeat(64);
        assert_eq!(observe(d.path(), &id)?, Observation::NotRecorded);
        prepare(d.path(), &id, Backend::Windows)?;
        assert_eq!(observe(d.path(), &id)?, Observation::Prepared);
        assert!(prepare(d.path(), &id, Backend::Windows).is_err());
        assert!(record_empty(d.path(), &other).is_err());
        record_empty(d.path(), &id)?;
        assert_eq!(observe(d.path(), &id)?, Observation::PriorEmptyObservation);
        assert!(record_empty(d.path(), &id).is_err());
        let (_, receipt) = paths(d.path(), &id)?;
        fs::write(receipt, b"wrong")?;
        assert!(observe(d.path(), &id).is_err());
        Ok(())
    }
}
