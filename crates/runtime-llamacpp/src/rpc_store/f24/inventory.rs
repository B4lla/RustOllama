//! Bounded diagnostic inventory under the existing exclusive F20 lock.
//! Read-only classification; not a clearance token or a recovery operation.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct Attempt {
    pub id: RunId,
    pub correlation: Option<Correlation>,
    pub target: RecoveryTarget,
}

impl RunStore {
    pub fn f24_inventory(&self) -> Result<Vec<Attempt>, Error> {
        let mut attempts = Vec::new();
        let mut reservations = BTreeSet::new();
        let mut executions = BTreeSet::new();
        for entry in fs::read_dir(&self.runs)? {
            if attempts.len() >= MAX_RUNS { return Err(Error::Limit); }
            let entry = entry?;
            let name = entry.file_name();
            let id = parse(name.to_str().ok_or(Error::Invalid)?)?;
            let path = entry.path();
            let correlation = inspect(&path, id)?;
            if let Some(c) = &correlation {
                if !reservations.insert(c.reservation) || !executions.insert(c.execution)
                    || inspect_schedule(&path, id)?.is_some() {
                    return Err(Error::Invalid);
                }
            }
            // Includes unbound pending markers: an interrupted write between
            // F20 intent and F24 correlation must block global admission.
            let target = self.recovery_target(id)?;
            attempts.push(Attempt { id, correlation, target });
        }
        attempts.sort_by_key(|a| (a.id.incarnation, a.id.job));
        Ok(attempts)
    }

    /// Avoid creating a new run store during metadata-only startup. A lock
    /// without its run directory is an incomplete store, not an empty one.
    pub fn open_existing_for_audit(root: &Path) -> Result<Option<Self>, Error> {
        private_dir(root)?;
        match fs::symlink_metadata(root.join("rpc-runs")) {
            Ok(_) => {
                // Both components must already exist. An audit must not
                // reconstruct an admission lock lost from a partial store.
                private_dir(&root.join("rpc-runs"))?;
                match fs::symlink_metadata(root.join("rpc-admission.lock")) {
                    Ok(m) if m.is_file() && m.permissions().mode() & 0o077 == 0 =>
                        Self::open(root).map(Some),
                    Ok(_) => Err(Error::Invalid),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::Unresolved),
                    Err(e) => Err(e.into()),
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match fs::symlink_metadata(root.join("rpc-admission.lock")) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                    Ok(_) => Err(Error::Unresolved),
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_store_does_not_create_and_partial_store_blocks() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        assert!(RunStore::open_existing_for_audit(dir.path()).map_err(|e| format!("{e:?}"))?.is_none());
        assert!(!dir.path().join("rpc-runs").exists());
        assert!(!dir.path().join("rpc-admission.lock").exists());
        OpenOptions::new().create_new(true).write(true).mode(0o600)
            .open(dir.path().join("rpc-admission.lock")).map_err(|e| e.to_string())?;
        assert!(matches!(RunStore::open_existing_for_audit(dir.path()), Err(Error::Unresolved)));
        assert!(!dir.path().join("rpc-runs").exists());
        fs::remove_file(dir.path().join("rpc-admission.lock")).map_err(|e| e.to_string())?;
        DirBuilder::new().mode(0o700).create(dir.path().join("rpc-runs")).map_err(|e| e.to_string())?;
        assert!(matches!(RunStore::open_existing_for_audit(dir.path()), Err(Error::Unresolved)));
        assert!(!dir.path().join("rpc-admission.lock").exists());
        Ok(())
    }
}
