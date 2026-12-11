//! Request-bound script execution boundary. No built-in shell or process spawn.
//! Only a trusted, independently sandboxed host executor may consume a request.
//! Skill activation and declared tools never confer execution permission.
use super::{Library, Result, Selection};
use crate::skills::{Activation, Error, studio::ResourceKind};
use ai_domain::RunId;
use ai_tool_broker::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout_ms: u64,
    pub output_bytes: usize,
}
pub struct Plan {
    request: Request,
    selection: Selection,
    path: String,
    interpreter_profile: String,
    executor_binding: [u8; 32],
    args: Vec<String>,
    run: RunId,
    attempt: u64,
    limits: Limits,
}
pub struct Execution<'a> {
    pub script: &'a [u8],
    pub path: &'a str,
    pub interpreter_profile: &'a str,
    pub executor_binding: [u8; 32],
    pub args: &'a [String],
    pub run: &'a RunId,
    pub attempt: u64,
    pub limits: Limits,
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}
fn profile_ok(profile: &str) -> bool {
    !profile.is_empty()
        && profile.len() <= 128
        && profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
impl Plan {
    /// Trusted host chooses the interpreter profile and binds its concrete
    /// binary, sandbox, cwd, environment and policy revision in executor_binding.
    /// The attempt must be unique within the authenticated run.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        library: &Library,
        scope: &Scope,
        selection: &Selection,
        path: &str,
        interpreter_profile: &str,
        executor_binding: [u8; 32],
        args: Vec<String>,
        run: RunId,
        attempt: u64,
        limits: Limits,
    ) -> Result<Self> {
        if attempt == 0
            || !profile_ok(interpreter_profile)
            || executor_binding == [0; 32]
            || !(1..=120_000).contains(&limits.timeout_ms)
            || !(1..=1024 * 1024).contains(&limits.output_bytes)
            || args.len() > 64
            || args.iter().any(|a| a.len() > 4096 || a.contains('\0'))
            || args.iter().map(String::len).sum::<usize>() > 16 * 1024
        {
            return Err(Error::Invalid);
        }
        let entry = library.selected(scope, selection, Activation::Manual)?;
        let resource = entry
            .review
            .resources
            .iter()
            .find(|r| r.path == path && r.kind == ResourceKind::Script)
            .ok_or(Error::Unavailable)?;
        let mut hash = Sha256::new();
        field(&mut hash, b"rust-ai-skill-script-v1");
        field(&mut hash, run.as_str().as_bytes());
        field(&mut hash, &attempt.to_le_bytes());
        field(&mut hash, &library.revision().to_le_bytes());
        field(&mut hash, entry.review.review_sha256.as_bytes());
        field(&mut hash, path.as_bytes());
        field(&mut hash, resource.sha256.as_bytes());
        field(&mut hash, interpreter_profile.as_bytes());
        field(&mut hash, &executor_binding);
        field(&mut hash, &limits.timeout_ms.to_le_bytes());
        field(&mut hash, &(limits.output_bytes as u64).to_le_bytes());
        field(&mut hash, &(args.len() as u64).to_le_bytes());
        for arg in &args {
            field(&mut hash, arg.as_bytes());
        }
        let request = Request {
            scope: scope.clone(),
            action: Action::Execute,
            fingerprint: hash.finalize().into(),
        };
        Ok(Self {
            request,
            selection: selection.clone(),
            path: path.into(),
            interpreter_profile: interpreter_profile.into(),
            executor_binding,
            args,
            run,
            attempt,
            limits,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// A one-shot approval is mandatory even if a generic Allow rule exists.
    /// The host must enforce confinement, expiry during execution, cancellation,
    /// process-tree limits, and record a durable attempt before starting.
    pub fn dispatch<T>(
        self,
        library: &Library,
        current_binding: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now_ms: u64,
        execute: impl FnOnce(Execution<'_>) -> Result<T>,
    ) -> Result<T> {
        if current_binding != self.executor_binding {
            return Err(Error::Stale);
        }
        let entry = library.selected(&self.request.scope, &self.selection, Activation::Manual)?;
        if policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Unavailable);
        }
        let authorized = policy
            .authorize(&self.request, Some(approval), now_ms)
            .map_err(|_| Error::Unavailable)?;
        if !authorized.matches(&self.request, now_ms) {
            return Err(Error::Unavailable);
        }
        let raw = entry
            .package
            .resources
            .iter()
            .find(|r| r.path == self.path)
            .ok_or(Error::Integrity)?;
        execute(Execution {
            script: &raw.bytes,
            path: &self.path,
            interpreter_profile: &self.interpreter_profile,
            executor_binding: self.executor_binding,
            args: &self.args,
            run: &self.run,
            attempt: self.attempt,
            limits: self.limits,
        })
    }
}

/// Owned, authorized bytes for a trusted asynchronous executor. No caller
/// can construct this value directly; only Plan may produce it.
pub struct OwnedExecution {
    pub script: Vec<u8>,
    pub path: String,
    pub interpreter_profile: String,
    pub executor_binding: [u8; 32],
    pub args: Vec<String>,
    pub run: RunId,
    pub attempt: u64,
    pub limits: Limits,
    _authorization: AuthorizationSeal,
}
// Module-private seal: do not replace with a public constructor or weaken
// the one-shot approval boundary just to satisfy Clippy.
struct AuthorizationSeal;
impl Plan {
    /// Consume the one-shot approval before any durable claim or spawn.
    #[cfg(feature = "skill-studio-storage")]
    pub(super) fn authorize_owned(
        self,
        library: &Library,
        current_binding: [u8; 32],
        policy: &Policy,
        approval: Approval,
        now_ms: u64,
    ) -> Result<OwnedExecution> {
        self.dispatch(library, current_binding, policy, approval, now_ms, |e| {
            Ok(OwnedExecution {
                script: e.script.to_vec(),
                path: e.path.into(),
                interpreter_profile: e.interpreter_profile.into(),
                executor_binding: e.executor_binding,
                args: e.args.to_vec(),
                run: e.run.clone(),
                attempt: e.attempt,
                limits: e.limits,
                _authorization: AuthorizationSeal,
            })
        })
    }
}
