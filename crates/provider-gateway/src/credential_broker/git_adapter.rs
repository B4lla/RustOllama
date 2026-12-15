//! Principal-side Git consumer. A remote worker supplies only the broker's
//! opaque operation IDs. A trusted registry resolves the reviewed target.
//! This module does not spawn a process, handle Git credentials, or perform
//! network I/O. F05/F08 host must implement the isolated LocalGitAdapter.
use super::{Access, AccountKey, Dispatch, GitAction, GitOperation, Hash, Operation, Outcome};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidTarget,
    InvalidRef,
    Scope,
    Unsupported,
    UntrustedHost,
    Uncertain,
}

/// Conservative initial allowlist: exact github.com HTTPS only. No raw
/// URLs, usernames, password, query, redirects, alternate protocols or ports.
#[derive(Clone, PartialEq, Eq)]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    pub fn github(owner: &str, name: &str) -> Result<Self, Error> {
        fn component(s: &str, max: usize, dots: bool) -> bool {
            !s.is_empty()
                && s.len() <= max
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || (dots && b == b'.')
                })
                && !s.ends_with('.')
                && !s.contains("..")
        }
        if !component(owner, 39, false)
            || !component(name, 100, true)
            || name.to_ascii_lowercase().ends_with(".git")
        {
            return Err(Error::InvalidTarget);
        }
        Ok(Self {
            owner: owner.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        })
    }

    pub fn https_url(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.name)
    }
    pub fn pull_request_path(&self, number: u64) -> String {
        format!("/repos/{}/{}/pulls/{number}", self.owner, self.name)
    }
    pub fn repository_id(&self) -> Hash {
        digest(
            b"rustollama.git.repository.v1",
            &[self.owner.as_bytes(), self.name.as_bytes()],
        )
    }
    pub fn remote_id(&self) -> Hash {
        digest(b"rustollama.git.remote.v1", &[self.https_url().as_bytes()])
    }
}

/// Restricted subset of Git branch names. No revision expressions, options,
/// refspec wildcards, path aliases, reflog syntax or ambiguous full refs.
#[derive(Clone, PartialEq, Eq)]
pub struct Branch(String);
impl Branch {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn new(name: &str) -> Result<Self, Error> {
        if name.is_empty()
            || name.len() > 200
            || name == "HEAD"
            || name.starts_with("refs/")
            || name.contains("..")
            || name.split('/').any(|part| {
                part.is_empty()
                    || !part.as_bytes()[0].is_ascii_alphanumeric()
                    || part.ends_with('.')
                    || part.to_ascii_lowercase().ends_with(".lock")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            })
        {
            return Err(Error::InvalidRef);
        }
        Ok(Self(name.to_owned()))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    Clone { branch: Branch, staging: Hash },
    Fetch { branch: Branch, staging: Hash },
    PullRequestRead { number: u64 },
}

impl Request {
    pub fn operation(&self, repo: &Repository) -> Result<GitOperation, Error> {
        let (action, parameters) = match self {
            Self::Clone { branch, staging } | Self::Fetch { branch, staging } => {
                if *staging == [0; 32] {
                    return Err(Error::InvalidTarget);
                }
                let (action, tag): (_, &[u8]) = if matches!(self, Self::Clone { .. }) {
                    (GitAction::Clone, b"clone")
                } else {
                    (GitAction::Fetch, b"fetch")
                };
                (
                    action,
                    digest(
                        b"rustollama.git.parameters.v1",
                        &[tag, branch.0.as_bytes(), staging],
                    ),
                )
            }
            Self::PullRequestRead { number } => {
                if *number == 0 {
                    return Err(Error::InvalidTarget);
                }
                (
                    GitAction::PullRequestRead,
                    digest(
                        b"rustollama.git.parameters.v1",
                        &[b"pr_read", &number.to_be_bytes()],
                    ),
                )
            }
        };
        Ok(GitOperation {
            action,
            repository: repo.repository_id(),
            remote: repo.remote_id(),
            parameters,
            push_precondition: None,
        })
    }
}

/// Domain-separated length-prefixed digests avoid delimiter ambiguity.
/// These bind reviewed metadata, not passwords or provider credentials.
fn digest(domain: &[u8], fields: &[&[u8]]) -> Hash {
    let mut h = Sha256::new();
    h.update(domain);
    for value in fields {
        h.update((value.len() as u64).to_be_bytes());
        h.update(value);
    }
    h.finalize().into()
}

/// Host observation from the trusted process supervisor and registry.
/// Booleans are attestations, not an isolation mechanism. The actual host
/// must verify them and serialize effects with revocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostObservation {
    pub repository: Hash,
    pub remote: Hash,
    pub parameters: Hash,
    pub account: AccountKey,
    pub policy_revision: Hash,
    pub staging: Option<Hash>,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub executable_verified: bool,
    pub isolated_config: bool,
    pub local_account_verified: bool,
    pub exact_egress_verified: bool,
    pub process_tree_supervised: bool,
    pub staging_verified: bool,
}

/// Typed command plan. No executable path, shell, environment inheritance,
/// arbitrary extra arguments or credentials. Only the trusted host adapter
/// may interpret this. For CLI operations it must supply a verified local
/// Git/GCM/SSH mechanism, isolation, private staging and process supervision.
pub enum Invocation {
    Git {
        args: Vec<String>,
        staging: Hash,
        fresh: bool,
    },
    GitHubPullRequest {
        path: String,
    },
}

pub struct Prepared {
    access: Access,
    invocation: Invocation,
    account: AccountKey,
    deadline_ms: u64,
    max_result_bytes: u64,
}

impl Prepared {
    pub fn access(&self) -> &Access {
        &self.access
    }
    pub fn invocation(&self) -> &Invocation {
        &self.invocation
    }
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn max_result_bytes(&self) -> u64 {
        self.max_result_bytes
    }
}

/// A synchronous trusted adapter returns only a typed outcome. It is not
/// a generic credential helper or shell API. It must enforce deadlines,
/// cancellation, actual egress, child cleanup and zero raw remote output.
/// No default adapter: absence is a product blocker, not a mock success.
pub trait LocalGitAdapter {
    fn execute(&mut self, prepared: &Prepared) -> Outcome;
}

pub(super) fn prepare(
    now: u64,
    d: &Dispatch,
    repo: &Repository,
    request: &Request,
    host: &HostObservation,
) -> Result<Prepared, Error> {
    let Operation::Git(op) = &d.access().operation else {
        return Err(Error::Unsupported);
    };
    if op.action == GitAction::Push {
        return Err(Error::Unsupported);
    }
    let expected = request.operation(repo)?;
    if *op != expected
        || host.repository != op.repository
        || host.remote != op.remote
        || host.parameters != op.parameters
        || host.account != d.access().credential.account
        || host.policy_revision != d.access().policy_revision
    {
        return Err(Error::Scope);
    }
    if now < host.observed_ms
        || now >= host.valid_until_ms
        || now >= d.deadline_ms()
        || host.valid_until_ms.saturating_sub(host.observed_ms) > super::MAX_TTL
        || !host.executable_verified
        || !host.isolated_config
        || !host.local_account_verified
        || !host.exact_egress_verified
        || !host.process_tree_supervised
    {
        return Err(Error::UntrustedHost);
    }
    let invocation = match request {
        Request::Clone { branch, staging } | Request::Fetch { branch, staging } => {
            if host.staging != Some(*staging) || !host.staging_verified {
                return Err(Error::UntrustedHost);
            }
            // Defence in depth, NOT a sandbox. The host must additionally
            // deny system/global/local includes, URL rewrites, inherited
            // GIT_* / proxy variables, non-allowlisted helper binaries,
            // hooks, alternate object stores and unsafe filesystem access.
            let mut args: Vec<String> = [
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.https.allow=always",
                "-c",
                "http.followRedirects=false",
                "-c",
                "http.sslVerify=true",
                "-c",
                "credential.useHttpPath=true",
                "-c",
                "credential.interactive=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                "fetch.bundleURI=false",
                "-c",
                "maintenance.auto=false",
                "-c",
                "gc.auto=0",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            let fresh = matches!(request, Request::Clone { .. });
            if fresh {
                args.extend(
                    [
                        "clone",
                        "--bare",
                        "--single-branch",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--template=",
                        "--branch",
                    ]
                    .into_iter()
                    .map(str::to_owned),
                );
                args.push(branch.0.clone());
                args.extend([
                    "--".to_owned(),
                    repo.https_url(),
                    "repository.git".to_owned(),
                ]);
            } else {
                args.extend(
                    [
                        "-C",
                        "repository.git",
                        "fetch",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--no-auto-maintenance",
                        "--no-write-fetch-head",
                        "--no-prune",
                        "--",
                    ]
                    .into_iter()
                    .map(str::to_owned),
                );
                args.push(repo.https_url());
                args.push(format!(
                    "refs/heads/{}:refs/rustollama/incoming/{}",
                    branch.0, branch.0
                ));
            }
            Invocation::Git {
                args,
                staging: *staging,
                fresh,
            }
        }
        Request::PullRequestRead { number } => {
            if host.staging.is_some() {
                return Err(Error::Scope);
            }
            Invocation::GitHubPullRequest {
                path: repo.pull_request_path(*number),
            }
        }
    };
    Ok(Prepared {
        access: d.access().clone(),
        invocation,
        account: host.account.clone(),
        deadline_ms: d.deadline_ms().min(host.valid_until_ms),
        max_result_bytes: d.access().limits.max_result_bytes,
    })
}

/// Full GitHub SHA-1 object ID, not a branch, abbreviated SHA or revision
/// expression. Zero, abbreviated and mixed-format object IDs are rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectId(String);
impl ObjectId {
    pub fn parse(value: &str) -> Result<Self, Error> {
        if value.len() != 40
            || !value.bytes().all(|b| b.is_ascii_hexdigit())
            || value.bytes().all(|b| b == b'0')
        {
            return Err(Error::InvalidRef);
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Initial mutation allowlist: one existing branch, an exact old/new commit,
/// private staging and fast-forward only. No create/delete, tags, mirror,
/// arbitrary refspecs, implicit leases or force-only operation.
#[derive(Clone, PartialEq, Eq)]
pub struct PushPlan {
    branch: Branch,
    staging: Hash,
    previous: ObjectId,
    source: ObjectId,
}
impl PushPlan {
    pub fn new(
        branch: Branch,
        staging: Hash,
        previous: ObjectId,
        source: ObjectId,
    ) -> Result<Self, Error> {
        if staging == [0; 32] || previous == source {
            return Err(Error::InvalidTarget);
        }
        Ok(Self {
            branch,
            staging,
            previous,
            source,
        })
    }
    pub fn operation(&self, repo: &Repository) -> GitOperation {
        let parameters = digest(
            b"rustollama.git.push.parameters.v1",
            &[
                self.branch.0.as_bytes(),
                &self.staging,
                self.source.as_str().as_bytes(),
            ],
        );
        let precondition = digest(
            b"rustollama.git.push.precondition.v1",
            &[
                &repo.repository_id(),
                &repo.remote_id(),
                &parameters,
                self.previous.as_str().as_bytes(),
            ],
        );
        GitOperation {
            action: GitAction::Push,
            repository: repo.repository_id(),
            remote: repo.remote_id(),
            parameters,
            push_precondition: Some(precondition),
        }
    }
}

/// Additional trusted host observations for mutation. The actual
/// supervisor must check commit type, ancestry against exact object IDs
/// with replace refs/grafts disabled, and the reviewed remote ref under
/// the same containment boundary. These fields are not worker claims.
pub struct PushObservation {
    pub base: HostObservation,
    pub remote_before: ObjectId,
    pub source_commit: ObjectId,
    pub fast_forward_verified: bool,
    pub isolated_object_graph_verified: bool,
    pub exact_lease_supported: bool,
    pub mutation_policy_verified: bool,
}

pub struct PreparedPush {
    access: Access,
    operation: GitOperation,
    plan: PushPlan,
    account: AccountKey,
    args: Vec<String>,
    deadline_ms: u64,
}
impl PreparedPush {
    pub fn access(&self) -> &Access {
        &self.access
    }
    pub fn operation(&self) -> &GitOperation {
        &self.operation
    }
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn staging(&self) -> Hash {
        self.plan.staging
    }
    pub fn previous(&self) -> &ObjectId {
        &self.plan.previous
    }
    pub fn source(&self) -> &ObjectId {
        &self.plan.source
    }
    pub fn args(&self) -> &[String] {
        &self.args
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
}

/// Separate split-phase push path only; the synchronous lab adapter stays
/// read-only. The lease is explicit, never based on a tracking branch.
/// A lease alone is not a fast-forward check, hence the separate ancestry
/// evidence. The physical adapter must enforce these conditions itself.
pub(super) fn prepare_push(
    now: u64,
    d: &Dispatch,
    repo: &Repository,
    plan: &PushPlan,
    observation: &PushObservation,
) -> Result<PreparedPush, Error> {
    let Operation::Git(op) = &d.access().operation else {
        return Err(Error::Unsupported);
    };
    let host = &observation.base;
    if *op != plan.operation(repo)
        || host.repository != op.repository
        || host.remote != op.remote
        || host.parameters != op.parameters
        || host.account != d.access().credential.account
        || host.policy_revision != d.access().policy_revision
        || host.staging != Some(plan.staging)
        || observation.remote_before != plan.previous
        || observation.source_commit != plan.source
    {
        return Err(Error::Scope);
    }
    if now < host.observed_ms
        || now >= host.valid_until_ms
        || now >= d.deadline_ms()
        || host.valid_until_ms.saturating_sub(host.observed_ms) > super::MAX_TTL
        || !host.executable_verified
        || !host.isolated_config
        || !host.local_account_verified
        || !host.exact_egress_verified
        || !host.process_tree_supervised
        || !host.staging_verified
        || !observation.fast_forward_verified
        || !observation.isolated_object_graph_verified
        || !observation.exact_lease_supported
        || !observation.mutation_policy_verified
    {
        return Err(Error::UntrustedHost);
    }
    let destination = format!("refs/heads/{}", plan.branch.0);
    let mut args: Vec<String> = [
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "-c",
        "http.followRedirects=false",
        "-c",
        "http.sslVerify=true",
        "-c",
        "credential.useHttpPath=true",
        "-c",
        "credential.interactive=false",
        "-c",
        "push.followTags=false",
        "-c",
        "push.recurseSubmodules=no",
        "-c",
        "maintenance.auto=false",
        "-c",
        "gc.auto=0",
        "-C",
        "repository.git",
        "push",
        "--porcelain",
        "--no-follow-tags",
        "--recurse-submodules=no",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(format!(
        "--force-with-lease={destination}:{}",
        plan.previous.as_str()
    ));
    args.extend([
        "--".to_owned(),
        repo.https_url(),
        format!("{}:{destination}", plan.source.as_str()),
    ]);
    Ok(PreparedPush {
        access: d.access().clone(),
        operation: op.clone(),
        plan: plan.clone(),
        account: host.account.clone(),
        args,
        deadline_ms: d.deadline_ms().min(host.valid_until_ms),
    })
}

/// Exact post-effect observation. Exit code, HTTP success or a bare stop
/// ACK are insufficient. Failure/cancellation is clean only with verified
/// no mutation and unchanged destination. Any other state is ambiguous.
pub struct PushTerminal {
    pub operation: GitOperation,
    pub outcome: Outcome,
    pub remote_after: ObjectId,
    pub effects_resolved: bool,
    pub remote_ref_verified: bool,
    pub exact_update_acknowledged: bool,
    pub no_mutation_verified: bool,
}
impl PushTerminal {
    pub(super) fn verified(&self, prepared: &PreparedPush) -> Result<Outcome, Error> {
        if self.operation != prepared.operation
            || !self.effects_resolved
            || !self.remote_ref_verified
        {
            return Err(Error::Uncertain);
        }
        match self.outcome {
            Outcome::Completed
                if self.exact_update_acknowledged
                    && !self.no_mutation_verified
                    && self.remote_after == prepared.plan.source =>
            {
                Ok(self.outcome)
            }
            Outcome::FailedClean | Outcome::CancelledClean
                if self.no_mutation_verified
                    && !self.exact_update_acknowledged
                    && self.remote_after == prepared.plan.previous =>
            {
                Ok(self.outcome)
            }
            _ => Err(Error::Uncertain),
        }
    }
}
