//! Restricted remote import orchestration. The host owns network policy,
//! credentials and process supervision. No Git invocation in this module.
use super::*;

pub(super) const CLONE_INTENT: &str = "remote-clone-intent.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneRequest {
    pub workspace_id: String,
    pub project_id: String,
    pub remote: String,
    pub destination: PathBuf,
    pub control: PathBuf,
    pub commit_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneReview {
    pub request: CloneRequest,
    pub registry_sha256: String,
    pub approval: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CloneRecoveryReview {
    pub creation: CloneReview,
    pub state: WorktreeRecoveryState,
    pub registry_sha256: String,
    pub approval: String,
}

/// Trusted, authorized host contract. Resolve the exact OID as a commit,
/// use the reviewed HTTPS endpoint only (including redirects/DNS policy),
/// prevent remote helpers, unsafe config/hooks/filters, submodules and
/// LFS auto-download, use local credential mediation and fence processes.
/// On success verify actual remote identity and checkout integrity and
/// reap the whole child tree. Never retry or clean up implicitly.
/// The review itself is not a credential or permission grant.
pub trait RemoteCloner {
    fn clone_detached(&mut self, review: &CloneReview) -> Result<()>;
}

/// Independent host verification before adopting or abandoning an intent.
/// Must establish authorization, termination and, for adoption, exact remote,
/// commit and checkout integrity under an exclusive lease.
pub trait CloneAuthority {
    fn verify_quiescent(&mut self, review: &CloneRecoveryReview) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    review: CloneReview,
}

/// Provisional strict subset: lowercase DNS names, ASCII repository path,
/// no credentials, ports, IP literals, query, fragments, percent-escapes
/// or remote helper syntax. This is syntax validation, not an SSRF policy;
/// the network broker must separately authorize the endpoint and resolution.
fn validate_remote(remote: &str) -> Result<()> {
    if remote.len() > 2048 {
        return Err(Error::Limit);
    }
    let rest = remote.strip_prefix("https://").ok_or(Error::Unsupported)?;
    let (host, path) = rest.split_once('/').ok_or(Error::Unsupported)?;
    let labels: Vec<_> = host.split('.').collect();
    if host.len() > 253
        || labels.len() < 2
        || !labels
            .last()
            .is_some_and(|s| s.bytes().any(|b| b.is_ascii_lowercase()))
        || labels.iter().any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err(Error::Unsupported);
    }
    let components: Vec<_> = path.split('/').collect();
    if components.len() < 2
        || components.len() > 16
        || components.iter().any(|part| {
            part.is_empty()
                || part.len() > 255
                || part.starts_with(['.', '-'])
                || part.ends_with('.')
                || part.contains("..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn approval(review: &CloneReview) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-remote-clone-v1",
        &review.request,
        &review.registry_sha256,
    ))?))
}

impl FolderBindings {
    fn clone_paths(&self, request: &CloneRequest) -> Result<CloneRequest> {
        validate_remote(&request.remote)?;
        if !valid_id(&request.workspace_id)
            || !valid_id(&request.project_id)
            || !commit_oid_valid(&request.commit_oid)
            || !request.destination.is_absolute()
        {
            return Err(Error::Unsupported);
        }
        let parent = private_dir(request.destination.parent().ok_or(Error::UnsafePath)?)?;
        let name = request
            .destination
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::UnsafePath)?;
        if !valid_id(name) || name.starts_with('-') {
            return Err(Error::UnsafePath);
        }
        super::super::segments(name)?;
        let destination = parent.join(name);
        let control = private_dir(&request.control)?;
        if overlaps(&destination, &control)
            || overlaps(&destination, &self.directory)
            || overlaps(&control, &self.directory)
        {
            return Err(Error::Conflict);
        }
        for b in self.registry.bindings.values() {
            if b.project_id == request.project_id {
                continue;
            }
            for target in [&destination, &control] {
                if overlaps(target, &b.root) || overlaps(target, &b.control) {
                    return Err(Error::Conflict);
                }
                if let Some(admin) = &b.worktree_admin {
                    if overlaps(target, worktree_common(admin)?) {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        Ok(CloneRequest {
            destination,
            control,
            ..request.clone()
        })
    }

    /// Review only; no DNS, filesystem creation or credential lookup.
    pub fn review_clone(&self, request: &CloneRequest) -> Result<CloneReview> {
        absent(&self.directory.join(INTENT_FILE))?;
        absent(&self.directory.join(CLONE_INTENT))?;
        absent(&self.directory.join(super::restore::RESTORE_INTENT))?;
        if self.registry.bindings.contains_key(&request.project_id) {
            return Err(Error::Conflict);
        }
        if self.registry.bindings.len() >= MAX_BINDINGS {
            return Err(Error::Limit);
        }
        let request = self.clone_paths(request)?;
        absent(&request.destination)?;
        let mut review = CloneReview {
            request,
            registry_sha256: self.registry_sha256()?,
            approval: String::new(),
        };
        review.approval = approval(&review)?;
        Ok(review)
    }

    fn publish_clone_intent(&self, review: &CloneReview) -> Result<()> {
        let bytes = serde_json::to_vec(&Intent {
            version: 1,
            review: review.clone(),
        })?;
        if bytes.len() > MAX_INTENT {
            return Err(Error::Limit);
        }
        let mut stage = tempfile::NamedTempFile::new_in(&self.directory)?;
        stage.write_all(&bytes)?;
        stage.as_file().sync_all()?;
        stage
            .persist_noclobber(self.directory.join(CLONE_INTENT))
            .map_err(|e| e.error)?;
        sync_directory(&self.directory)
    }

    fn read_clone_intent(&self) -> Result<CloneReview> {
        let intent: Intent = serde_json::from_slice(&read_bounded(
            &self.directory.join(CLONE_INTENT),
            MAX_INTENT,
        )?)?;
        if intent.version != 1
            || !valid_hash(&intent.review.registry_sha256)
            || approval(&intent.review)? != intent.review.approval
            || self.clone_paths(&intent.review.request)? != intent.review.request
        {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(intent.review)
    }

    fn clear_clone_intent(&self, expected: &CloneReview) -> Result<()> {
        if self.read_clone_intent()? != *expected {
            return Err(Error::Conflict);
        }
        fs::remove_file(self.directory.join(CLONE_INTENT))?;
        sync_directory(&self.directory)
    }

    fn clone_binding_review(&self, review: &CloneReview) -> Result<BindingReview> {
        let r = &review.request;
        if private_dir(&r.destination)? != r.destination {
            return Err(Error::Conflict);
        }
        let binding = self.review(
            &r.workspace_id,
            &r.project_id,
            &r.destination,
            &r.control,
            FolderOrigin::ExistingGit,
        )?;
        if binding.git.as_ref().map(|g| &g.head)
            != Some(&GitHead::Detached {
                oid: r.commit_oid.clone(),
            })
        {
            return Err(Error::Conflict);
        }
        Ok(binding)
    }

    /// Host must authorize the actual remote operation separately.
    /// The durable intent remains on any error; no implicit retry or deletion.
    pub fn clone_project(
        &mut self,
        review: &CloneReview,
        confirmed: bool,
        host: &mut impl RemoteCloner,
    ) -> Result<FolderBinding> {
        if !confirmed || self.review_clone(&review.request)? != *review {
            return Err(Error::Conflict);
        }
        self.publish_clone_intent(review)?;
        host.clone_detached(review)?;
        let binding = self.clone_binding_review(review)?;
        if binding.registry_sha256 != review.registry_sha256 {
            return Err(Error::Conflict);
        }
        let result = self.register(&binding, true)?;
        self.clear_clone_intent(review)?;
        Ok(result)
    }

    /// Metadata alone never proves checkout completion. A malformed or
    /// mismatched existing destination remains an unresolved partial result.
    pub fn review_clone_recovery(&self) -> Result<CloneRecoveryReview> {
        let creation = self.read_clone_intent()?;
        let r = &creation.request;
        let present = directory_present(&r.destination)?;
        let state = if let Ok(existing) = self.get(&r.project_id) {
            if !present
                || existing.workspace_id != r.workspace_id
                || existing.root != r.destination
                || existing.control != r.control
                || existing.origin != FolderOrigin::ExistingGit
                || existing.worktree_admin.is_some()
                || inspect_git_root(&r.destination)?.head
                    != (GitHead::Detached {
                        oid: r.commit_oid.clone(),
                    })
            {
                return Err(Error::Conflict);
            }
            WorktreeRecoveryState::AlreadyRegistered
        } else if !present {
            WorktreeRecoveryState::NoArtifacts
        } else if self.clone_binding_review(&creation).is_ok() {
            WorktreeRecoveryState::ReadyToAdopt
        } else {
            WorktreeRecoveryState::Partial
        };
        let registry_sha256 = self.registry_sha256()?;
        let approval = digest(&serde_json::to_vec(&(
            "rust-ai-remote-clone-recovery-v1",
            &creation,
            state,
            &registry_sha256,
        ))?);
        Ok(CloneRecoveryReview {
            creation,
            state,
            registry_sha256,
            approval,
        })
    }

    /// Require independent host verification, and re-check the review after
    /// that verification. No Git process and no deletion of the destination.
    pub fn recover_clone(
        &mut self,
        review: &CloneRecoveryReview,
        confirmed: bool,
        authority: &mut impl CloneAuthority,
    ) -> Result<Option<FolderBinding>> {
        if !confirmed
            || self.review_clone_recovery()? != *review
            || review.state == WorktreeRecoveryState::Partial
        {
            return Err(Error::Conflict);
        }
        authority.verify_quiescent(review)?;
        if self.review_clone_recovery()? != *review {
            return Err(Error::Conflict);
        }
        let result = match review.state {
            WorktreeRecoveryState::NoArtifacts => None,
            WorktreeRecoveryState::ReadyToAdopt => {
                let binding = self.clone_binding_review(&review.creation)?;
                Some(self.register(&binding, true)?)
            }
            WorktreeRecoveryState::AlreadyRegistered => {
                Some(self.get(&review.creation.request.project_id)?.clone())
            }
            WorktreeRecoveryState::Partial => return Err(Error::Conflict),
        };
        self.clear_clone_intent(&review.creation)?;
        Ok(result)
    }
}
