//! Principal-side Git CLI supervisor using the concrete contained process
//! task. Only the broker's typed clone/fetch/push plan supplies arguments.
//! The daemon must resolve the exact account, verified Git executable,
//! private staging, config isolation, credentials and egress before launch.
//! No fallback to an uncontained child, arbitrary argv, shell, API token
//! injection, retry, or mapping process exit alone to external success.
use super::{Clock, Error, RegisteredCollector, RegisteredRun, Service, StopSignal};
use crate::credential_broker::{
    Access, GitAction, GitOperation, Grant, Hash, Live, Node, Operation, Outcome,
    git_adapter::{self, Invocation, Prepared, PreparedPush, PushTerminal},
    local_process::{ContainedTask, GroupCleanup, Report, TreeObservation, TreeReview},
    supervised::{self, Control, GitSupervisor, LaunchError, PushSupervisor},
};
use crate::credential_vault::OsStore;
use std::{ffi::{OsStr, OsString}, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[cfg(target_os = "linux")]
pub mod staging;

/// Exact immutable launch scope. No request-derived paths or CLI args
/// are accepted from workers; the principal resolves the physical review.
pub struct Target {
    access: Access,
    staging: Hash,
    review: TreeReview,
}
impl Target {
    pub fn new(access: Access, staging: Hash, review: TreeReview) -> Result<Self, Error> {
        let Operation::Git(op) = &access.operation else { return Err(Error::Configuration); };
        if !matches!(op.action, GitAction::Clone | GitAction::Fetch | GitAction::Push)
            || staging == [0;32] || !review.args.is_empty()
            || !review.program.is_absolute() || !review.cwd.is_absolute()
        {
            return Err(Error::Configuration);
        }
        // Keep the command surface limited to a separately verified Git
        // installation. The name alone is not executable identity.
        let name = review.program.file_name().and_then(OsStr::to_str);
        #[cfg(windows)]
        let valid_name = name.is_some_and(|s| s.eq_ignore_ascii_case("git.exe"));
        #[cfg(target_os = "linux")]
        let valid_name = name == Some("git");
        if !valid_name { return Err(Error::Configuration); }
        Ok(Self { access, staging, review })
    }

    fn matches(&self, access: &Access, staging: Hash) -> bool {
        self.access == *access && self.staging == staging
    }
    fn matches_host(&self, live: &Live, operation: &GitOperation,
        host: &git_adapter::HostObservation) -> bool
    {
        self.matches(&live.access, host.staging.unwrap_or([0;32]))
            && live.access.operation == Operation::Git(operation.clone())
            && host.repository == operation.repository
            && host.remote == operation.remote
            && host.parameters == operation.parameters
            && host.account == live.access.credential.account
            && host.policy_revision == live.access.policy_revision
            && host.executable_verified && host.isolated_config
            && host.local_account_verified && host.exact_egress_verified
            && host.process_tree_supervised && host.staging_verified
    }

    fn into_review(mut self, args: &[String]) -> TreeReview {
        // No appended arguments from the target registry. Only the
        // reviewed broker plan (including the exact lease for push).
        self.review.args = args.iter().map(|arg| OsString::from(arg.as_str())).collect();
        self.review
    }
}

/// Correlation envelope for post-effect evidence from the trusted host.
/// Contains no secret, filesystem path or remote output.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pub grant: Grant,
    pub handle: Hash,
    pub access: Access,
    pub staging: Hash,
}

/// Captured only from the actual ContainedTask, never from IPC.
pub struct Completed {
    identity: Identity,
    report: Report,
    // Principal-local only. Correlate the actual launch directory with
    // a pre-pinned staging verifier, not just its opaque registry ID.
    staging_root: PathBuf,
    control: Control,
    stop: StopSignal,
}
impl Completed {
    pub fn identity(&self) -> &Identity { &self.identity }
    pub fn report(&self) -> &Report { &self.report }
    pub fn staging_root(&self) -> &Path { &self.staging_root }
}

/// Host evidence must describe this exact completed effect. The provider
/// must verify the staged object/ref result, config/credential cleanup,
/// and (for push) exact remote acknowledgement plus current destination.
/// A successful process status, guessed SHA or generic stop ACK is not
/// sufficient. No new mutation may occur during observation.
pub struct Postcondition {
    pub identity: Identity,
    pub staging_result_verified: bool,
    pub credential_copies_cleared: bool,
    pub no_pending_external_effects: bool,
    pub result: VerifiedResult,
}
pub enum VerifiedResult {
    Read,
    Push(PushTerminal),
}

/// Principal-local observer of independently established evidence. The
/// future must be cancellation-safe and bounded; only independently
/// contained, read-only offline probes are permitted. No remote mutation,
/// credential use or automatic retry to manufacture a postcondition.
pub trait PostconditionVerifier {
    /// A configured secret delivery route must never fall back to
    /// ordinary Git or push when called through a generic supervisor.
    fn allows_plain_launch(&self) -> bool { true }

    /// Optional synchronous preflight against the actual immutable target,
    /// before the physical effect. Existing host verifiers still have to
    /// establish their own trusted evidence. No network or process launch.
    fn preflight(&self, _access: &Access, _staging: Hash, _root: &Path) -> Result<(), Error> {
        Ok(())
    }

    fn verify<'a>(&'a mut self, completed: &'a Completed)
        -> impl std::future::Future<Output = Result<Postcondition, Error>> + 'a;
}

/// Only naturally successful completion with positive group emptiness is
/// eligible for ordinary publication. A killed descendant or helper
/// failure, even with an empty group, must use explicit reconciliation.
fn clean_success(report: &Report) -> bool {
    report.tree_empty() && report.group == GroupCleanup::Empty
        && matches!(report.observation, TreeObservation::Exited(status) if status.success())
        && matches!(report.child, crate::credential_broker::local_process::Cleanup::Reaped(status)
            if status.success())
}

fn terminal(completed: &Completed, proof: Postcondition) -> Result<supervised::Observation, Error> {
    if proof.identity != completed.identity || !clean_success(&completed.report)
        || !proof.staging_result_verified || !proof.credential_copies_cleared
        || !proof.no_pending_external_effects
    {
        return Err(Error::Recovery);
    }
    let Operation::Git(operation) = &completed.identity.access.operation else {
        return Err(Error::Recovery);
    };
    let terminal = match (operation.action, proof.result) {
        (GitAction::Clone | GitAction::Fetch, VerifiedResult::Read) => supervised::Terminal::Git {
            outcome: Outcome::Completed, effects_resolved: true,
        },
        (GitAction::Push, VerifiedResult::Push(push))
            if push.operation == *operation && push.outcome == Outcome::Completed
                && push.effects_resolved && push.remote_ref_verified
                && push.exact_update_acknowledged && !push.no_mutation_verified =>
        {
            // The journal independently checks the exact PreparedPush
            // precondition and source/destination against this terminal.
            supervised::Terminal::Push(push)
        }
        _ => return Err(Error::Recovery),
    };
    Ok(supervised::Observation {
        grant: completed.identity.grant, handle: completed.identity.handle, terminal,
    })
}

async fn wait_observer_stop(stop: &mut tokio::sync::watch::Receiver<bool>) {
    loop {
        if *stop.borrow() || stop.changed().await.is_err() { return; }
    }
}

pub struct ContainedGit<V> {
    target: Option<Target>,
    verifier: V,
    task: Option<ContainedTask>,
    identity: Option<Identity>,
    completed: Option<Completed>,
    staging_root: Option<PathBuf>,
    observation_control: Option<Control>,
    #[cfg(target_os = "linux")]
    restart_slot: Option<staging::cleanup::restart::CustodySlot>,
    #[cfg(target_os = "linux")]
    execution_group: Option<crate::credential_broker::local_process::linux_tree::GroupIdentity>,
    consumed: bool,
}

impl<V: PostconditionVerifier> ContainedGit<V> {
    pub fn new(target: Target, verifier: V) -> Self {
        Self { target: Some(target), verifier, task: None, identity: None,
            completed: None, staging_root: None, observation_control: None,
            #[cfg(target_os = "linux")]
            restart_slot: None,
            #[cfg(target_os = "linux")]
            execution_group: None,
            consumed: false }
    }

    /// Check target scope before the grant is redeemed. The generic
    /// registered route still independently reviews Live and the grant.
    pub async fn start_read<B: OsStore>(
        self, service: Arc<Mutex<Service<B>>>, clock: &impl Clock,
        grant: Grant, peer: Node, live: &Live, repo: &git_adapter::Repository,
        request: &git_adapter::Request, host: &git_adapter::HostObservation,
    ) -> Result<RegisteredRun<B, Self>, Error> {
        let op = request.operation(repo).map_err(|_| Error::Configuration)?;
        if !self.verifier.allows_plain_launch() || !matches!(op.action, GitAction::Clone | GitAction::Fetch)
            || !self.target.as_ref().is_some_and(|t| t.matches_host(live, &op, host))
        {
            return Err(Error::Configuration);
        }
        let target = self.target.as_ref().ok_or(Error::Configuration)?;
        self.verifier.preflight(&target.access, target.staging, &target.review.cwd)?;
        RegisteredRun::start_git(service, clock, grant, peer, live, repo, request, host, self).await
    }

    pub async fn start_push<B: OsStore>(
        self, service: Arc<Mutex<Service<B>>>, clock: &impl Clock,
        grant: Grant, peer: Node, live: &Live, repo: &git_adapter::Repository,
        plan: &git_adapter::PushPlan, host: &git_adapter::PushObservation,
    ) -> Result<RegisteredRun<B, Self>, Error> {
        let op = plan.operation(repo);
        if !self.verifier.allows_plain_launch()
            || !self.target.as_ref().is_some_and(|t| t.matches_host(live, &op, &host.base))
            || !host.fast_forward_verified || !host.isolated_object_graph_verified
            || !host.exact_lease_supported || !host.mutation_policy_verified
        {
            return Err(Error::Configuration);
        }
        let target = self.target.as_ref().ok_or(Error::Configuration)?;
        self.verifier.preflight(&target.access, target.staging, &target.review.cwd)?;
        RegisteredRun::start_push(service, clock, grant, peer, live, repo, plan, host, self).await
    }

    fn launch_exact(&mut self, grant: &Grant, access: &Access,
        staging: Hash, args: &[String], deadline: u64, control: Control)
        -> Result<Hash, LaunchError>
    {
        if self.task.is_some() || self.identity.is_some() || self.consumed
            || control.stop_requested() || control.deadline_ms() > deadline
            || !self.target.as_ref().is_some_and(|t| t.matches(access, staging))
        {
            return Err(LaunchError::Unavailable);
        }
        let target = self.target.take().ok_or(LaunchError::Unavailable)?;
        self.verifier.preflight(access, staging, &target.review.cwd)
            .map_err(|_| LaunchError::Unavailable)?;
        let staging_root = target.review.cwd.clone();
        let observation_control = control.fork();
        #[cfg(target_os = "linux")]
        let task = {
            if self.restart_slot.is_some() && self.execution_group.is_none(){
                return Err(LaunchError::Unavailable);
            }
            ContainedTask::spawn_pinned(grant,target.into_review(args),control,
                self.execution_group.as_ref()).map_err(|_|LaunchError::Uncertain)?
        };
        #[cfg(not(target_os = "linux"))]
        let task = ContainedTask::spawn(grant, target.into_review(args), control)
            .map_err(|_| LaunchError::Uncertain)?;
        let handle = task.handle();
        self.identity = Some(Identity { grant: *grant, handle, access: access.clone(), staging });
        self.task = Some(task);
        self.staging_root = Some(staging_root);
        self.observation_control = Some(observation_control);
        Ok(handle)
    }
}
impl<V: PostconditionVerifier> GitSupervisor for ContainedGit<V> {
    fn launch(&mut self, grant: &Grant, prepared: &Prepared, control: Control)
        -> Result<Hash, LaunchError>
    {
        if !self.verifier.allows_plain_launch() { return Err(LaunchError::Unavailable); }
        let Invocation::Git { args, staging, .. } = prepared.invocation() else {
            return Err(LaunchError::Unavailable);
        };
        self.launch_exact(grant, prepared.access(), *staging, args, prepared.deadline_ms(), control)
    }
}
impl<V: PostconditionVerifier> PushSupervisor for ContainedGit<V> {
    fn launch(&mut self, grant: &Grant, prepared: &PreparedPush, control: Control)
        -> Result<Hash, LaunchError>
    {
        if !self.verifier.allows_plain_launch() { return Err(LaunchError::Unavailable); }
        self.launch_exact(grant, prepared.access(), prepared.staging(),
            prepared.args(), prepared.deadline_ms(), control)
    }
}
impl<V: PostconditionVerifier> RegisteredCollector for ContainedGit<V> {
    async fn collect_terminal(&mut self, grant: Grant, handle: Hash)
        -> Result<supervised::Observation, Error>
    {
        let identity = self.identity.as_ref().ok_or(Error::Recovery)?;
        if identity.grant != grant || identity.handle != handle || self.consumed {
            return Err(Error::Recovery);
        }
        if self.completed.is_none() {
            let report = self.task.as_mut().ok_or(Error::Recovery)?
                .collect(&grant, handle).await.map_err(|_| Error::Recovery)?;
            let staging_root = self.staging_root.clone().ok_or(Error::Recovery)?;
            let control = self.observation_control.take().ok_or(Error::Recovery)?;
            let stop = self.task.as_ref().ok_or(Error::Recovery)?.stop_signal()?;
            let control = control.bind_registered(stop.sender.subscribe());
            self.completed = Some(Completed { identity: identity.clone(), report, staging_root, control, stop });
        }
        let completed = self.completed.as_ref().ok_or(Error::Recovery)?;
        if !clean_success(&completed.report) {
            self.consumed = true;
            return Err(Error::Recovery);
        }
        // Retain the report if the outer collection wait is cancelled.
        // Observer errors/timeouts are terminal failures, not retries.
        let mut control = completed.control.fork();
        let mut stop = completed.stop.sender.subscribe();
        if *stop.borrow() { self.consumed = true; return Err(Error::Recovery); }
        let proof = tokio::select! {
            biased;
            _ = wait_observer_stop(&mut stop) => Err(Error::Recovery),
            result = control.observe(tokio::time::timeout(Duration::from_secs(20),
                self.verifier.verify(completed))) => match result {
                Ok(Ok(value)) => value,
                _ => Err(Error::Recovery),
            },
        };
        self.consumed = true;
        terminal(completed, proof?)
    }
    fn stop_signal(&self) -> Result<StopSignal, Error> {
        self.task.as_ref().ok_or(Error::StopFailed)?.stop_signal()
    }
    fn prepare_durable_close(&mut self,grant:&Grant,handle:Hash)->Result<(),Error>{
        let identity=self.identity.as_ref().ok_or(Error::Recovery)?;
        if identity.grant!=*grant || identity.handle!=handle {return Err(Error::Recovery);}
        #[cfg(target_os = "linux")]
        if let Some(slot)=&self.restart_slot {
            slot.seal_closed(grant,&identity.access)?;
        }
        Ok(())
    }

    fn release_after_close(&mut self,grant:&Grant,handle:Hash)->Result<(),Error>{
        let identity=self.identity.as_ref().ok_or(Error::Recovery)?;
        if identity.grant!=*grant || identity.handle!=handle {return Err(Error::Recovery);}
        #[cfg(target_os = "linux")]
        if let Some(slot)=&self.restart_slot {
            slot.release_closed(grant,&identity.access)?;
            self.restart_slot=None;
        }
        Ok(())
    }
}

/// Internal recovery collection; even a failed gate/exit can be recovered
/// with positive physical tree cleanup and independent effect evidence.
/// No successful ref is required. Retain the report for a later explicitly
/// reviewed recovery if a journal revision changed.
#[cfg(target_os = "linux")]
impl<V: PostconditionVerifier> ContainedGit<V> {
    async fn recovery_report(&mut self, plan: &super::RegisteredRecoveryPlan)
        -> Result<(&Identity, &Report), Error>
    {
        let identity = self.identity.as_ref().ok_or(Error::Recovery)?;
        if identity.grant != plan.grant() || identity.handle != plan.handle() {
            return Err(Error::Recovery);
        }
        self.consumed = true;
        if self.completed.is_none() {
            let task = self.task.as_mut().ok_or(Error::Recovery)?;
            let report = task.stop_and_collect(&identity.grant, identity.handle).await
                .map_err(|_| Error::Recovery)?;
            let staging_root = self.staging_root.clone().ok_or(Error::Recovery)?;
            let stop = task.stop_signal()?;
            let control = self.observation_control.take().ok_or(Error::Recovery)?
                .bind_registered(stop.sender.subscribe());
            self.completed = Some(Completed { identity: identity.clone(), report,
                staging_root, control, stop });
        }
        let completed = self.completed.as_ref().ok_or(Error::Recovery)?;
        if !completed.report.tree_empty() { return Err(Error::Recovery); }
        Ok((&completed.identity, &completed.report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_broker::local_process::{Cleanup, GroupCleanup};
    use std::process::ExitStatus;
    #[cfg(target_os = "linux")]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;

    #[test]
    fn only_natural_success_with_empty_tree_can_be_verified() {
        let success = ExitStatus::from_raw(0);
        let mut report = Report { observation: TreeObservation::Exited(success),
            child: Cleanup::Reaped(success), group: GroupCleanup::Empty };
        assert!(clean_success(&report));
        for group in [GroupCleanup::Terminated, GroupCleanup::TerminationRequested,
            GroupCleanup::Unconfirmed] {
            report.group = group;
            assert!(!clean_success(&report));
        }
        report.group = GroupCleanup::Empty;
        report.child = Cleanup::Unconfirmed;
        assert!(!clean_success(&report));
        report.child = Cleanup::Reaped(success);
        report.observation = TreeObservation::GateFailed;
        assert!(!clean_success(&report));
    }
}
