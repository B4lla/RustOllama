//! Workspace-owned skill library. The authenticated host owns this state and
//! supplies reviewed bytes. This is not a filesystem or broker authorization boundary.
use super::{
    Activation, Error, MAX_SKILLS, SkillMode,
    studio::{self, Package, PackageReview, Resource, ResourceKind},
};
use ai_tool_broker::Scope;
use std::collections::BTreeMap;

pub mod commands;
pub mod context;
pub mod instruction_io;
#[cfg(feature = "skill-studio-local")]
pub mod local;
pub mod package_io;
#[cfg(all(feature = "skill-studio-storage", target_os = "linux"))]
pub mod podman;
#[cfg(feature = "skill-studio-provider")]
pub mod provider;
#[cfg(feature = "skill-studio-storage")]
pub mod restricted;
#[cfg(feature = "skill-studio-storage")]
pub mod script_journal;
pub mod scripts;
pub mod snapshot;
#[cfg(feature = "skill-studio-storage")]
pub mod store;
#[cfg(feature = "skill-studio-storage")]
pub mod transfer;

const MAX_LIBRARY_BYTES: usize = 32 * 1024 * 1024;
const MAX_ASSIGNMENTS: usize = 4096;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedResource {
    pub path: String,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedPackage {
    pub name: String,
    pub origin: String,
    pub source: String,
    pub resources: Vec<OwnedResource>,
}
impl OwnedPackage {
    fn copy_from(package: &Package<'_>) -> Self {
        Self {
            name: package.directory_name.into(),
            origin: package.origin.into(),
            source: package.source.into(),
            resources: package
                .resources
                .iter()
                .map(|r| OwnedResource {
                    path: r.path.into(),
                    bytes: r.bytes.to_vec(),
                })
                .collect(),
        }
    }
    /// Explicit host export. Re-import must undergo a fresh review.
    pub fn with_package<T>(&self, f: impl FnOnce(&Package<'_>) -> T) -> T {
        let resources: Vec<_> = self
            .resources
            .iter()
            .map(|r| Resource {
                path: &r.path,
                bytes: &r.bytes,
            })
            .collect();
        f(&Package {
            directory_name: &self.name,
            origin: &self.origin,
            source: &self.source,
            resources: &resources,
        })
    }
}
struct Entry {
    review: PackageReview,
    package: OwnedPackage,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AssignmentKey {
    project: Option<String>,
    conversation: Option<String>,
    name: String,
}
impl AssignmentKey {
    fn new(scope: &Scope, name: &str) -> Self {
        Self {
            project: scope.project.as_ref().map(|x| x.as_str().to_owned()),
            conversation: scope.conversation.as_ref().map(|x| x.as_str().to_owned()),
            name: name.into(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    scope: Scope,
    revision: u64,
    name: String,
    review_sha256: String,
    mode: SkillMode,
}
impl Selection {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn mode(&self) -> SkillMode {
        self.mode
    }
}
pub struct Library {
    workspace: Scope,
    revision: u64,
    entries: BTreeMap<String, Entry>,
    assignments: BTreeMap<AssignmentKey, SkillMode>,
    total_bytes: usize,
}
impl Library {
    pub fn new(workspace: Scope) -> Result<Self> {
        if workspace.project.is_some() || workspace.conversation.is_some() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            workspace,
            revision: 0,
            entries: BTreeMap::new(),
            assignments: BTreeMap::new(),
            total_bytes: 0,
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn scope(&self) -> &Scope {
        &self.workspace
    }
    fn check_scope(&self, scope: &Scope) -> Result<()> {
        if scope.owner != self.workspace.owner || scope.workspace != self.workspace.workspace {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    fn next(&self, expected: u64) -> Result<u64> {
        if expected != self.revision {
            return Err(Error::Stale);
        }
        self.revision.checked_add(1).ok_or(Error::Limit)
    }
    pub fn reviews(&self) -> impl Iterator<Item = &PackageReview> {
        self.entries.values().map(|entry| &entry.review)
    }
    /// Create a source-only skill, or import with resources via import().
    pub fn create(
        &mut self,
        expected: u64,
        name: &str,
        origin: &str,
        source: &str,
        reviewed: &str,
    ) -> Result<()> {
        self.import(
            expected,
            &Package {
                directory_name: name,
                origin,
                source,
                resources: &[],
            },
            reviewed,
        )
    }
    /// Import exactly the reviewed package. No automatic overwrite or activation.
    pub fn import(&mut self, expected: u64, package: &Package<'_>, reviewed: &str) -> Result<()> {
        let revision = self.next(expected)?;
        let review = studio::review_package(package)?;
        if review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        if self.entries.contains_key(&review.header.name) {
            return Err(Error::Collision);
        }
        let total = self
            .total_bytes
            .checked_add(review.total_bytes)
            .ok_or(Error::Limit)?;
        if self.entries.len() >= MAX_SKILLS || total > MAX_LIBRARY_BYTES {
            return Err(Error::Limit);
        }
        let name = review.header.name.clone();
        self.entries.insert(
            name,
            Entry {
                review,
                package: OwnedPackage::copy_from(package),
            },
        );
        self.total_bytes = total;
        self.revision = revision;
        Ok(())
    }
    /// Replace the exact reviewed version. Any content or resource change revokes
    /// all assignments; even an unchanged source does not preserve old references.
    pub fn edit(
        &mut self,
        expected: u64,
        previous: &str,
        candidate: &Package<'_>,
        reviewed: &str,
    ) -> Result<()> {
        let revision = self.next(expected)?;
        let review = studio::review_package(candidate)?;
        let name = review.header.name.clone();
        let old = self.entries.get(&name).ok_or(Error::Unavailable)?;
        if old.review.review_sha256 != previous || review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        if old.review.origin != review.origin {
            return Err(Error::Invalid);
        }
        if old.review == review {
            return Ok(());
        }
        let total = self
            .total_bytes
            .checked_sub(old.review.total_bytes)
            .ok_or(Error::Integrity)?
            .checked_add(review.total_bytes)
            .ok_or(Error::Limit)?;
        if total > MAX_LIBRARY_BYTES {
            return Err(Error::Limit);
        }
        self.entries.insert(
            name.clone(),
            Entry {
                review,
                package: OwnedPackage::copy_from(candidate),
            },
        );
        self.assignments.retain(|key, _| key.name != name);
        self.total_bytes = total;
        self.revision = revision;
        Ok(())
    }
    pub fn delete(&mut self, expected: u64, name: &str, reviewed: &str) -> Result<()> {
        let revision = self.next(expected)?;
        let entry = self.entries.get(name).ok_or(Error::Unavailable)?;
        if entry.review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        let total = self
            .total_bytes
            .checked_sub(entry.review.total_bytes)
            .ok_or(Error::Integrity)?;
        self.entries.remove(name);
        self.assignments.retain(|key, _| key.name != name);
        self.total_bytes = total;
        self.revision = revision;
        Ok(())
    }
    /// The caller must separately authorize export to its destination.
    pub fn export(&self, expected: u64, name: &str, reviewed: &str) -> Result<OwnedPackage> {
        if expected != self.revision {
            return Err(Error::Stale);
        }
        let entry = self.entries.get(name).ok_or(Error::Unavailable)?;
        if entry.review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        entry.package.with_package(|p| {
            if studio::review_package(p)? != entry.review {
                return Err(Error::Integrity);
            }
            Ok(entry.package.clone())
        })
    }
    /// Assign at workspace, project or exact conversation scope. Off is an
    /// explicit override, not removal. The host verifies membership of IDs.
    pub fn assign(
        &mut self,
        expected: u64,
        scope: &Scope,
        name: &str,
        reviewed: &str,
        mode: SkillMode,
    ) -> Result<()> {
        self.check_scope(scope)?;
        let revision = self.next(expected)?;
        let entry = self.entries.get(name).ok_or(Error::Unavailable)?;
        if entry.review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        let key = AssignmentKey::new(scope, name);
        if self.assignments.get(&key) == Some(&mode) {
            return Ok(());
        }
        if !self.assignments.contains_key(&key) && self.assignments.len() >= MAX_ASSIGNMENTS {
            return Err(Error::Limit);
        }
        self.assignments.insert(key, mode);
        self.revision = revision;
        Ok(())
    }
    /// Remove the exact override and restore inheritance.
    pub fn unassign(
        &mut self,
        expected: u64,
        scope: &Scope,
        name: &str,
        reviewed: &str,
    ) -> Result<()> {
        self.check_scope(scope)?;
        let revision = self.next(expected)?;
        let entry = self.entries.get(name).ok_or(Error::Unavailable)?;
        if entry.review.review_sha256 != reviewed {
            return Err(Error::Stale);
        }
        if self
            .assignments
            .remove(&AssignmentKey::new(scope, name))
            .is_some()
        {
            self.revision = revision;
        }
        Ok(())
    }
    pub fn effective_mode(&self, scope: &Scope, name: &str) -> Result<SkillMode> {
        self.check_scope(scope)?;
        if !self.entries.contains_key(name) {
            return Err(Error::Unavailable);
        }
        let mut key = AssignmentKey::new(scope, name);
        if let Some(mode) = self.assignments.get(&key) {
            return Ok(*mode);
        }
        key.conversation = None;
        if let Some(mode) = self.assignments.get(&key) {
            return Ok(*mode);
        }
        key.project = None;
        Ok(self
            .assignments
            .get(&key)
            .copied()
            .unwrap_or(SkillMode::Off))
    }
    /// Metadata-only discovery. No body or resource bytes before activation.
    pub fn discover(&self, scope: &Scope) -> Result<Vec<(&PackageReview, Selection)>> {
        self.check_scope(scope)?;
        if scope.conversation.is_none() {
            return Err(Error::Invalid);
        }
        let mut selected = Vec::new();
        for (name, entry) in &self.entries {
            let mode = self.effective_mode(scope, name)?;
            if mode != SkillMode::Off {
                selected.push((
                    &entry.review,
                    Selection {
                        scope: scope.clone(),
                        revision: self.revision,
                        name: name.clone(),
                        review_sha256: entry.review.review_sha256.clone(),
                        mode,
                    },
                ));
            }
        }
        Ok(selected)
    }
    fn selected(
        &self,
        scope: &Scope,
        selection: &Selection,
        activation: Activation,
    ) -> Result<&Entry> {
        self.check_scope(scope)?;
        if scope != &selection.scope {
            return Err(Error::Unavailable);
        }
        if selection.revision != self.revision {
            return Err(Error::Stale);
        }
        let entry = self
            .entries
            .get(&selection.name)
            .ok_or(Error::Unavailable)?;
        let mode = self.effective_mode(scope, &selection.name)?;
        if mode == SkillMode::Off
            || (mode == SkillMode::Manual && activation == Activation::Suggested)
        {
            return Err(Error::Unavailable);
        }
        if mode != selection.mode || selection.review_sha256 != entry.review.review_sha256 {
            return Err(Error::Stale);
        }
        entry.package.with_package(|p| {
            if studio::review_package(p)? != entry.review {
                return Err(Error::Integrity);
            }
            Ok(())
        })?;
        Ok(entry)
    }
    /// Returns untrusted instruction text for a host-approved model context.
    pub fn materialize(
        &self,
        scope: &Scope,
        selection: &Selection,
        activation: Activation,
    ) -> Result<&str> {
        let entry = self.selected(scope, selection, activation)?;
        Ok(studio::parse_skill(&entry.package.name, &entry.package.source)?.body)
    }
    /// Lazy context resources are exact, reviewed, and never scripts.
    /// No implicit file access or execution is performed.
    pub fn context_resource(
        &self,
        scope: &Scope,
        selection: &Selection,
        activation: Activation,
        path: &str,
    ) -> Result<&[u8]> {
        let entry = self.selected(scope, selection, activation)?;
        let resource = entry
            .review
            .resources
            .iter()
            .find(|r| r.path == path)
            .ok_or(Error::Unavailable)?;
        if resource.kind == ResourceKind::Script {
            return Err(Error::Unavailable);
        }
        entry
            .package
            .resources
            .iter()
            .find(|r| r.path == path)
            .map(|r| r.bytes.as_slice())
            .ok_or(Error::Integrity)
    }
}
