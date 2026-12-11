//! Explicit import/export service for the persisted library. The caller must
//! authenticate the user, provide stable authorized filesystem roots and
//! serialize writers to those roots. Broker approvals are NOT OS permissions.
use super::{
    OwnedPackage, package_io,
    store::{State, Store, StoreError, Version},
    studio,
};
use crate::skills::Error;
use ai_tool_broker::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum TransferError {
    Skill(Error),
    Io(package_io::IoError),
    Store(StoreError),
    Denied,
    DestinationExists,
    PublishedDurabilityUnknown,
}
impl From<Error> for TransferError {
    fn from(e: Error) -> Self {
        Self::Skill(e)
    }
}
impl From<package_io::IoError> for TransferError {
    fn from(e: package_io::IoError) -> Self {
        Self::Io(e)
    }
}
impl From<StoreError> for TransferError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
type Result<T> = std::result::Result<T, TransferError>;

fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}
fn canonical_input(path: &Path) -> Result<PathBuf> {
    // No resolution of symlinks or implicit current-working-directory lookup.
    if !path.is_absolute()
        || path.to_str().is_none()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::Invalid.into());
    }
    Ok(path.to_path_buf())
}
fn authorize(request: &Request, policy: &Policy, grant: Approval, now_ms: u64) -> Result<()> {
    if policy.decide(request) != Decision::Ask {
        return Err(TransferError::Denied);
    }
    let a = policy
        .authorize(request, Some(grant), now_ms)
        .map_err(|_| TransferError::Denied)?;
    if !a.matches(request, now_ms) {
        return Err(TransferError::Denied);
    }
    Ok(())
}
fn scoped(store: &Store, scope: &Scope, member: &impl Fn(&Scope) -> bool) -> Result<()> {
    if store.scope() != scope || !member(scope) {
        return Err(TransferError::Denied);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}
pub struct ImportPlan {
    request: Request,
    path: PathBuf,
    kind: Kind,
    name: String,
    origin: String,
    operation: [u8; 32],
}
impl ImportPlan {
    /// operation is a unique authenticated host operation ID. It prevents
    /// approvals being accidentally reused across separate user operations.
    pub fn prepare(
        scope: Scope,
        path: &Path,
        kind: Kind,
        name: &str,
        origin: &str,
        operation: [u8; 32],
    ) -> Result<Self> {
        if scope.project.is_some()
            || scope.conversation.is_some()
            || operation == [0; 32]
            || !super::super::valid_name(name)
            || origin.is_empty()
            || origin.len() > 128
            || !origin
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(Error::Invalid.into());
        }
        let path = canonical_input(path)?;
        if kind == Kind::Directory && path.file_name().and_then(|p| p.to_str()) != Some(name) {
            return Err(Error::Invalid.into());
        }
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-skill-import-read-v1");
        field(&mut h, &operation);
        field(&mut h, path.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(
            &mut h,
            &[match kind {
                Kind::File => 0,
                Kind::Directory => 1,
            }],
        );
        field(&mut h, name.as_bytes());
        field(&mut h, origin.as_bytes());
        let request = Request {
            scope,
            action: Action::Read,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            request,
            path,
            kind,
            name: name.into(),
            origin: origin.into(),
            operation,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// Read only after approval. Keep the captured immutable package in memory
    /// for the second review; commit never reopens the source path.
    pub fn read(
        self,
        store: &Store,
        expected: Version,
        member: impl Fn(&Scope) -> bool,
        policy: &Policy,
        grant: Approval,
        now_ms: u64,
    ) -> Result<ImportReview> {
        scoped(store, &self.request.scope, &member)?;
        authorize(&self.request, policy, grant, now_ms)?;
        let package = match self.kind {
            Kind::File => package_io::import_file(&self.path, &self.name, &self.origin)?,
            Kind::Directory => package_io::import_directory(&self.path, &self.origin)?,
        };
        let review = package.with_package(studio::review_package)?;
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-skill-import-install-v1");
        field(&mut h, &self.operation);
        field(&mut h, &self.request.fingerprint);
        field(&mut h, &expected.generation().to_le_bytes());
        field(&mut h, &expected.fingerprint());
        field(&mut h, review.review_sha256.as_bytes());
        let request = Request {
            scope: self.request.scope,
            action: Action::Install,
            fingerprint: h.finalize().into(),
        };
        Ok(ImportReview {
            request,
            expected,
            package,
            review,
        })
    }
}
pub struct ImportReview {
    request: Request,
    expected: Version,
    package: OwnedPackage,
    review: studio::PackageReview,
}
impl ImportReview {
    pub fn review(&self) -> &studio::PackageReview {
        &self.review
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// Insert the exact reviewed bytes transactionally; existing names and
    /// changed database generations fail without replacing anything.
    pub async fn install(
        self,
        store: &Store,
        member: impl Fn(&Scope) -> bool,
        policy: &Policy,
        grant: Approval,
        now_ms: u64,
    ) -> Result<State> {
        scoped(store, &self.request.scope, &member)?;
        authorize(&self.request, policy, grant, now_ms)?;
        let (state, ()) = store
            .update(self.expected, member, |editor| {
                editor.import(&self.package, &self.review.review_sha256)
            })
            .await?;
        Ok(state)
    }
}
pub struct ExportPlan {
    request: Request,
    expected: Version,
    parent: PathBuf,
    name: String,
    reviewed: String,
}
impl ExportPlan {
    pub fn prepare(
        store: &Store,
        state: &State,
        parent: &Path,
        name: &str,
        reviewed: &str,
        operation: [u8; 32],
    ) -> Result<Self> {
        if operation == [0; 32] {
            return Err(Error::Invalid.into());
        }
        let parent = canonical_input(parent)?;
        // Validate the name against the current library without copying bytes.
        if !state
            .library()
            .reviews()
            .any(|r| r.header.name == name && r.review_sha256 == reviewed)
        {
            return Err(Error::Stale.into());
        }
        if state.library().scope() != store.scope() {
            return Err(TransferError::Denied);
        }
        let expected = state.version();
        let mut h = Sha256::new();
        field(&mut h, b"rust-ai-skill-export-v1");
        field(&mut h, &operation);
        field(&mut h, &expected.generation().to_le_bytes());
        field(&mut h, &expected.fingerprint());
        field(&mut h, parent.to_str().ok_or(Error::Invalid)?.as_bytes());
        field(&mut h, name.as_bytes());
        field(&mut h, reviewed.as_bytes());
        let request = Request {
            scope: store.scope().clone(),
            action: Action::Write,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            request,
            expected,
            parent,
            name: name.into(),
            reviewed: reviewed.into(),
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// Publish under a host-held exclusive destination lease (including
    /// non-cooperating writers excluded by ACLs). The parent must be private.
    /// No path-level API here can guarantee safety against hostile rename races.
    pub async fn publish(
        self,
        store: &Store,
        member: impl Fn(&Scope) -> bool,
        policy: &Policy,
        grant: Approval,
        now_ms: u64,
    ) -> Result<PathBuf> {
        scoped(store, &self.request.scope, &member)?;
        authorize(&self.request, policy, grant, now_ms)?;
        let state = store.load(&member).await?;
        if state.version() != self.expected {
            return Err(Error::Stale.into());
        }
        let package =
            state
                .library()
                .export(state.library().revision(), &self.name, &self.reviewed)?;
        package_io::publish_directory(&self.parent, &package, &self.reviewed).map_err(|e| match e {
            package_io::IoError::DestinationExists => TransferError::DestinationExists,
            package_io::IoError::PublishedDurabilityUnknown => {
                TransferError::PublishedDurabilityUnknown
            }
            other => TransferError::Io(other),
        })
    }
}
