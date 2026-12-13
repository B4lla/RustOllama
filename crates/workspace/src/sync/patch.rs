//! File-level three-way patch planning, without writes or automatic merge.
//! The host authenticates the revision observations and approves application.
use super::{Delta, Error, File, Manifest, Path, Revision};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: Path,
    pub base: Option<File>,
    pub current: Option<File>,
    pub remote: Option<File>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Ready(Manifest),
    Conflicts(Vec<Conflict>),
}

/// Merge exact file metadata and blob identities. Identical concurrent
/// changes are accepted; differing changes to the same path are conflicts.
/// The current revision must be the base or its direct child. A longer
/// chain requires independently verified ancestry, not sequence guessing.
pub fn plan(
    base: &Revision,
    current: &Revision,
    remote: &Revision,
    patch: &Delta,
) -> Result<Plan, Error> {
    patch.check(base, remote)?;
    if current.scope() != base.scope() || current.manifest().roots() != base.manifest().roots() {
        return Err(Error::Scope);
    }
    if current.hash() != base.hash() {
        Delta::between(base, current)?;
    }
    let index = |rev: &Revision| -> BTreeMap<Path, File> {
        rev.manifest()
            .files()
            .map(|f| (f.path.clone(), f.clone()))
            .collect()
    };
    let b = index(base);
    let c = index(current);
    let r = index(remote);
    let paths: BTreeSet<_> = b.keys().chain(c.keys()).chain(r.keys()).collect();
    let mut files = Vec::new();
    let mut conflicts = Vec::new();
    for path in paths {
        let before = b.get(path);
        let local = c.get(path);
        let incoming = r.get(path);
        let chosen = if incoming == before || local == incoming {
            local
        } else if local == before {
            incoming
        } else {
            conflicts.push(Conflict {
                path: path.clone(),
                base: before.cloned(),
                current: local.cloned(),
                remote: incoming.cloned(),
            });
            continue;
        };
        if let Some(file) = chosen {
            files.push(file.clone());
        }
    }
    if !conflicts.is_empty() {
        return Ok(Plan::Conflicts(conflicts));
    }
    // Revalidate the combined manifest, including cross-branch case aliases
    // and file/directory collisions. An invalid combined tree is never applied.
    Ok(Plan::Ready(Manifest::new(
        base.manifest().roots().to_vec(),
        files,
        true,
    )?))
}
