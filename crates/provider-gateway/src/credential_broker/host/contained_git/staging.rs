//! Linux principal-local, read-only staging witness for clone/fetch.
//! Pins directory identities before launch, resolves the exact reviewed
//! destination ref, and rechecks after independent object/cleanup evidence.
//! Assumes the daemon has exclusive private staging and prevents concurrent
//! writers, mounts, links and credential leakage. It is not a sandbox,
//! a Git object parser, a credential cleaner or a remote attestor.
use super::{Completed, Identity, Postcondition, PostconditionVerifier, VerifiedResult, clean_success};
use crate::credential_broker::{Access, GitAction, GitOperation, Hash, Operation,
    git_adapter::{ObjectId, Repository, Request}};
use crate::credential_broker::host::Error;
use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub mod graph;
pub mod cleanup;

const REF_LIMIT: u64 = 256;
const PACKED_LIMIT: u64 = 2 * 1024 * 1024;
const MAX_PACKED_RECORDS: usize = 32_768;
const IO_BUDGET: Duration = Duration::from_millis(250);

fn check_time(deadline: Instant) -> Result<(), Error> {
    if Instant::now() >= deadline { Err(Error::Recovery) } else { Ok(()) }
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn directory(path: &Path) -> Result<File, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Recovery)?;
    if !meta.is_dir() || fs::canonicalize(path).map_err(|_| Error::Recovery)? != path {
        return Err(Error::Recovery);
    }
    let file = File::open(path).map_err(|_| Error::Recovery)?;
    let opened = file.metadata().map_err(|_| Error::Recovery)?;
    if !opened.is_dir() || !same(&meta, &opened) { return Err(Error::Recovery); }
    Ok(file)
}
fn still_directory(path: &Path, pinned: &File) -> Result<(), Error> {
    let current = directory(path)?;
    if !same(&current.metadata().map_err(|_| Error::Recovery)?,
        &pinned.metadata().map_err(|_| Error::Recovery)?)
    {
        return Err(Error::Recovery);
    }
    Ok(())
}
fn absent(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(_) => Err(Error::Recovery),
    }
}
/// Reject symlinks, non-regular files, multiple hardlinks, mounts and
/// unexpected paths. The exclusive staging lease is mandatory: safe std
/// path operations do not provide openat2 or hostile-writer race immunity.
fn read_optional(root: &Path, relative: &Path, limit: u64, deadline: Instant)
    -> Result<Option<Vec<u8>>, Error>
{
    check_time(deadline)?;
    let root_meta = fs::symlink_metadata(root).map_err(|_| Error::Recovery)?;
    let mut path = root.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(component) = parts.next() {
        let Component::Normal(name) = component else { return Err(Error::Recovery); };
        path.push(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Recovery),
        };
        if meta.dev() != root_meta.dev() { return Err(Error::Recovery); }
        if parts.peek().is_some() {
            if !meta.is_dir() { return Err(Error::Recovery); }
            continue;
        }
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > limit
            || fs::canonicalize(&path).map_err(|_| Error::Recovery)? != path
        {
            return Err(Error::Recovery);
        }
        let mut file = File::open(&path).map_err(|_| Error::Recovery)?;
        let opened = file.metadata().map_err(|_| Error::Recovery)?;
        if !same(&meta, &opened) || !opened.is_file() || opened.nlink() != 1 {
            return Err(Error::Recovery);
        }
        let mut bytes = Vec::new();
        (&mut file).take(limit + 1).read_to_end(&mut bytes).map_err(|_| Error::Recovery)?;
        let after = fs::symlink_metadata(&path).map_err(|_| Error::Recovery)?;
        let fd = file.metadata().map_err(|_| Error::Recovery)?;
        if bytes.len() as u64 > limit || bytes.len() as u64 != opened.len()
            || !same(&opened, &after) || !same(&opened, &fd)
            || after.nlink() != 1 || after.len() != opened.len()
            || fd.len() != opened.len()
            || after.mtime() != opened.mtime() || after.mtime_nsec() != opened.mtime_nsec()
            || after.ctime() != opened.ctime() || after.ctime_nsec() != opened.ctime_nsec()
        {
            return Err(Error::Recovery);
        }
        check_time(deadline)?;
        return Ok(Some(bytes));
    }
    Err(Error::Recovery)
}
fn line(bytes: &[u8]) -> Result<&str, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Recovery)?;
    let text = text.strip_suffix('\n').ok_or(Error::Recovery)?;
    if text.is_empty() || text.bytes().any(|b| b.is_ascii_control()) {
        return Err(Error::Recovery);
    }
    Ok(text)
}
fn oid(text: &str) -> Result<ObjectId, Error> {
    if text.bytes().any(|b| b.is_ascii_uppercase()) { return Err(Error::Recovery); }
    ObjectId::parse(text).map_err(|_| Error::Recovery)
}
fn packed_ref(bytes: &[u8], target: &str, deadline: Instant) -> Result<Option<ObjectId>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Recovery)?;
    if !text.is_empty() && !text.ends_with('\n') { return Err(Error::Recovery); }
    let mut seen = BTreeSet::new();
    let mut result = None;
    let mut peel_allowed = false;
    for (index, record) in text.lines().enumerate() {
        if index >= MAX_PACKED_RECORDS { return Err(Error::Recovery); }
        check_time(deadline)?;
        if record.bytes().any(|b| b.is_ascii_control()) { return Err(Error::Recovery); }
        if index == 0 && record.starts_with("# pack-refs with:") { continue; }
        if let Some(value) = record.strip_prefix('^') {
            if !peel_allowed { return Err(Error::Recovery); }
            let _ = oid(value)?;
            peel_allowed = false;
            continue;
        }
        let (value, name) = record.split_once(' ').ok_or(Error::Recovery)?;
        // This is a conservative structural check, never a path lookup
        // for an unrelated packed ref. Only target is resolved on disk.
        if !name.starts_with("refs/") || name.ends_with('/')
            || name.split('/').any(|p| p.is_empty() || p == "." || p == "..")
            || name.bytes().any(|b| b.is_ascii_whitespace())
            || name.starts_with("refs/replace/")
            || !seen.insert(name)
        {
            return Err(Error::Recovery);
        }
        let value = oid(value)?;
        if name == target { result = Some(value); }
        peel_allowed = name.starts_with("refs/tags/");
    }
    Ok(result)
}
fn read_ref(repo: &Path, target: &str, deadline: Instant) -> Result<ObjectId, Error> {
    let loose = read_optional(repo, Path::new(target), REF_LIMIT, deadline)?
        .map(|bytes| line(&bytes).and_then(oid)).transpose()?;
    let packed = read_optional(repo, Path::new("packed-refs"), PACKED_LIMIT, deadline)?
        .map(|bytes| packed_ref(&bytes, target, deadline)).transpose()?.flatten();
    // Git's files backend allows a newer loose ref to shadow an older
    // packed ref. Malformed files or symbolic target refs still fail closed.
    loose.or(packed).ok_or(Error::Recovery)
}
fn require_no_lock(repo: &Path, target: &str) -> Result<(), Error> {
    for name in ["config.lock", "HEAD.lock", "packed-refs.lock"] {
        if !absent(&repo.join(name))? { return Err(Error::Recovery); }
    }
    if !absent(&repo.join(format!("{target}.lock")))? { return Err(Error::Recovery); }
    Ok(())
}
fn require_local_objects(repo: &Path) -> Result<(), Error> {
    // Reject alternate stores, shallow/promisor repositories requiring
    // external fetch, and replace refs. Object validity remains separate.
    for name in ["objects/info/alternates", "objects/info/http-alternates",
        "shallow", "shallow.lock", "refs/replace", "info/grafts", "commondir"]
    {
        if !absent(&repo.join(name))? { return Err(Error::Recovery); }
    }
    let objects = directory(&repo.join("objects"))?;
    let repo_meta = fs::symlink_metadata(repo).map_err(|_| Error::Recovery)?;
    if objects.metadata().map_err(|_| Error::Recovery)?.dev() != repo_meta.dev() {
        return Err(Error::Recovery);
    }
    // The independently trusted object verifier must also reject replace
    // refs in packed-refs, promisor packs and nonlocal object backends.
    Ok(())
}

/// Pinned private root and, for fetch, the existing bare repository.
/// A clone requires that repository.git is absent before the operation.
/// The host must enforce a private same-filesystem staging lease.
pub struct ReadStaging {
    root: PathBuf,
    root_handle: File,
    original_repo: Option<File>,
    operation: GitOperation,
    staging: Hash,
    target: String,
}
impl ReadStaging {
    pub fn open(root: PathBuf, repo: &Repository, request: &Request) -> Result<Self, Error> {
        let (branch, staging, fresh) = match request {
            Request::Clone { branch, staging } => (branch, *staging, true),
            Request::Fetch { branch, staging } => (branch, *staging, false),
            Request::PullRequestRead { .. } => return Err(Error::Configuration),
        };
        let operation = request.operation(repo).map_err(|_| Error::Configuration)?;
        let root_handle = directory(&root)?;
        let path = root.join("repository.git");
        let original_repo = if fresh {
            if !absent(&path)? { return Err(Error::Configuration); }
            None
        } else {
            let handle = directory(&path)?;
            if handle.metadata().map_err(|_| Error::Recovery)?.dev()
                != root_handle.metadata().map_err(|_| Error::Recovery)?.dev()
            {
                return Err(Error::Recovery);
            }
            Some(handle)
        };
        let target = if fresh {
            format!("refs/heads/{}", branch.as_str())
        } else {
            format!("refs/rustollama/incoming/{}", branch.as_str())
        };
        Ok(Self { root, root_handle, original_repo, operation, staging, target })
    }

    fn scope(&self, access: &Access, staging: Hash, root: &Path) -> Result<(), Error> {
        if access.operation != Operation::Git(self.operation.clone())
            || staging != self.staging || root != self.root
        {
            return Err(Error::Configuration);
        }
        still_directory(&self.root, &self.root_handle)
    }

    fn before(&self, access: &Access, staging: Hash, root: &Path) -> Result<(), Error> {
        self.scope(access, staging, root)?;
        let repo = self.root.join("repository.git");
        if let Some(pinned) = &self.original_repo {
            still_directory(&repo, pinned)?;
            require_no_lock(&repo, &self.target)?;
            require_local_objects(&repo)?;
        } else if !absent(&repo)? {
            return Err(Error::Recovery);
        }
        Ok(())
    }

    fn observe(&self, completed: &Completed) -> Result<RefWitness, Error> {
        let deadline = Instant::now() + IO_BUDGET;
        let identity = completed.identity();
        self.scope(&identity.access, identity.staging, completed.staging_root())?;
        if !clean_success(completed.report()) { return Err(Error::Recovery); }
        let path = self.root.join("repository.git");
        let repo = directory(&path)?;
        if repo.metadata().map_err(|_| Error::Recovery)?.dev()
            != self.root_handle.metadata().map_err(|_| Error::Recovery)?.dev()
        {
            return Err(Error::Recovery);
        }
        if let Some(pinned) = &self.original_repo { still_directory(&path, pinned)?; }
        require_no_lock(&path, &self.target)?;
        require_local_objects(&path)?;
        if self.operation.action == GitAction::Clone {
            let head = read_optional(&path, Path::new("HEAD"), REF_LIMIT, deadline)?
                .ok_or(Error::Recovery)?;
            if line(&head)? != format!("ref: {}", self.target) { return Err(Error::Recovery); }
        }
        let object = read_ref(&path, &self.target, deadline)?;
        let metadata = repo.metadata().map_err(|_| Error::Recovery)?;
        still_directory(&path, &repo)?;
        still_directory(&self.root, &self.root_handle)?;
        check_time(deadline)?;
        Ok(RefWitness { identity: identity.clone(), reference: self.target.clone(),
            object, device: metadata.dev(), inode: metadata.ino() })
    }
}

/// Actual observed ref, not proof of commit existence or connectivity.
#[derive(Clone, PartialEq, Eq)]
pub struct RefWitness {
    identity: Identity,
    reference: String,
    object: ObjectId,
    device: u64,
    inode: u64,
}
impl RefWitness {
    pub fn identity(&self) -> &Identity { &self.identity }
    pub fn reference(&self) -> &str { &self.reference }
    pub fn object(&self) -> &ObjectId { &self.object }
}

/// Independent host observation of object integrity and cleanup. The
/// observer must validate the exact commit and its reachable graph from
/// the local isolated object store, not merely a filename or exit status.
/// No IPC claims or automatic lazy fetch. Keep the staging lease held
/// through broker closure; this evidence is not an OS privilege boundary.
pub struct ReadAttestation {
    pub witness: RefWitness,
    pub commit_and_graph_verified: bool,
    pub credential_copies_cleared: bool,
    pub no_pending_external_effects: bool,
}
pub trait ReadAttestor {
    fn allows_plain_launch(&self) -> bool { true }

    fn preflight(&self, _access: &Access, _staging: Hash, _root: &Path) -> Result<(), Error> {
        Ok(())
    }

    fn attest<'a>(&'a mut self, witness: &'a RefWitness, completed: &'a Completed)
        -> impl std::future::Future<Output = Result<ReadAttestation, Error>> + 'a;
}

/// Concrete PostconditionVerifier for the local ref/staging portion.
/// Object/credential/egress attestations are supplied by the independent
/// host. No default attestor can synthesize them.
pub struct ReadVerifier<A> {
    staging: ReadStaging,
    attestor: A,
}
impl<A: ReadAttestor> ReadVerifier<A> {
    pub fn new(staging: ReadStaging, attestor: A) -> Self {
        Self { staging, attestor }
    }
}
impl<A: ReadAttestor> PostconditionVerifier for ReadVerifier<A> {
    fn allows_plain_launch(&self) -> bool { self.attestor.allows_plain_launch() }

    fn preflight(&self, access: &Access, staging: Hash, root: &Path) -> Result<(), Error> {
        self.staging.before(access, staging, root)?;
        self.attestor.preflight(access, staging, root)
    }

    async fn verify<'a>(&'a mut self, completed: &'a Completed) -> Result<Postcondition, Error> {
        let before = self.staging.observe(completed)?;
        let proof = self.attestor.attest(&before, completed).await?;
        if proof.witness != before || !proof.commit_and_graph_verified
            || !proof.credential_copies_cleared || !proof.no_pending_external_effects
        {
            return Err(Error::Recovery);
        }
        // Reobserve the exact physical ref and directory after async
        // attestation. Do not silently adopt a changed result.
        if self.staging.observe(completed)? != before { return Err(Error::Recovery); }
        Ok(Postcondition { identity: before.identity,
            staging_result_verified: true, credential_copies_cleared: true,
            no_pending_external_effects: true, result: VerifiedResult::Read })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::credential_broker::git_adapter::Branch;
    use std::os::unix::fs::symlink;
    #[test]
    fn loose_ref_overrides_packed_but_malformed_ref_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("refs/heads")).unwrap();
        fs::write(root.join("packed-refs"), format!("# pack-refs with: peeled sorted\n{} refs/heads/main\n", "1".repeat(40))).unwrap();
        let wall = Instant::now() + Duration::from_secs(2);
        assert_eq!(read_ref(&root, "refs/heads/main", wall).unwrap().as_str(), "1".repeat(40));
        fs::write(root.join("refs/heads/main"), format!("{}\n", "2".repeat(40))).unwrap();
        assert_eq!(read_ref(&root, "refs/heads/main", wall).unwrap().as_str(), "2".repeat(40));
        fs::write(root.join("refs/heads/main"), "ref: refs/heads/other\n").unwrap();
        assert!(read_ref(&root, "refs/heads/main", wall).is_err());
    }
    #[test]
    fn packed_ref_rejects_duplicate_and_unframed_entries() {
        let wall = Instant::now() + Duration::from_secs(2);
        let duplicate = format!("{} refs/heads/main\n{} refs/heads/main\n", "1".repeat(40), "2".repeat(40));
        assert!(packed_ref(duplicate.as_bytes(), "refs/heads/main", wall).is_err());
        let unframed = format!("{} refs/heads/main", "1".repeat(40));
        assert!(packed_ref(unframed.as_bytes(), "refs/heads/main", wall).is_err());
    }
    #[test]
    fn path_links_and_lock_files_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::write(root.join("object"), format!("{}\n", "1".repeat(40))).unwrap();
        symlink(root.join("object"), root.join("ref")).unwrap();
        assert!(read_optional(&root, Path::new("ref"), REF_LIMIT,
            Instant::now() + IO_BUDGET).is_err());
        fs::hard_link(root.join("object"), root.join("hard")).unwrap();
        assert!(read_optional(&root, Path::new("object"), REF_LIMIT,
            Instant::now() + IO_BUDGET).is_err());
        fs::write(root.join("packed-refs.lock"), b"").unwrap();
        assert!(require_no_lock(&root, "refs/heads/main").is_err());
    }
    #[test]
    fn clone_requires_absent_repository_and_pinned_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = Repository::github("example", "project").unwrap();
        let request = Request::Clone { branch: Branch::new("main").unwrap(), staging: [1;32] };
        let witness = ReadStaging::open(root.clone(), &repo, &request).unwrap();
        assert_eq!(witness.target, "refs/heads/main");
        fs::create_dir(root.join("repository.git")).unwrap();
        assert!(ReadStaging::open(root, &repo, &request).is_err());
    }
}
