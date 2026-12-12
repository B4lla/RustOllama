//! Explicit split-phase model I/O for the real LocalService in the F20
//! adapter. No executor task is spawned. No std::sync::MutexGuard, F19
//! coordinator lock or Child is moved into an asynchronous HTTP operation.
use super::*;
use crate::{
    f24_receipts::joint::{Error as JointError, adapter::{Active, Core, Recovery, store::StoreHost}},
    inference_probe::{Measurement, Readiness, ReviewedWorkload},
};
use ai_performance::experiments::campaign::adapter::{Adapter, Ticket};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::watch;

const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation { Probe, Generate }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress { Idle, Pending, Ready, Measured }

/// Host constructs this only from the reviewed canonical workload. The
/// actual prompt is never logged. Token limits and duration are rechecked
/// by the HTTP client. A stopped/cancelled request is never replayed.
pub struct InferenceRequest {
    pub workload: ReviewedWorkload,
    pub budget: Duration,
}

struct Pending {
    id: Arc<AtomicBool>,
    cancel: watch::Sender<bool>,
}
#[derive(Default)]
pub(super) struct IoState {
    pending: Option<Pending>,
    ready: Option<(Arc<Endpoint>, ReadyEvidence)>,
    issued: bool,
    measured: bool,
}
impl IoState {
    pub(super) fn cancel(&mut self) {
        if let Some(p) = self.pending.take() {
            p.cancel.send_replace(true);
        }
        self.ready = None;
    }
    pub(super) fn abandoned(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.id.load(Ordering::Acquire))
    }
    pub(super) fn measured(&self) -> bool { self.measured }
    pub(super) fn ready(&self) -> bool { self.ready.is_some() }
    pub(super) fn verify_ready(&self, launcher: &Launcher, child: &mut Child,
        now: u64, sample: &Sample) -> bool {
        let Some((endpoint, proof)) = &self.ready else { return false; };
        launcher.endpoint_snapshot(child, endpoint, now).ok().flatten().is_some_and(|fresh|
            fresh.follows(proof) && fresh.sample().process_evidence() == sample.process_evidence())
    }
}

enum Request { Probe, Generate(InferenceRequest) }
impl Request {
    fn operation(&self) -> Operation {
        match self { Self::Probe => Operation::Probe, Self::Generate(_) => Operation::Generate }
    }
}

/// No Clone or public constructor. Dropping before synchronous acceptance
/// marks the exact pending operation abandoned; normal polling then fences
/// the trial. A stop cancels in-flight HTTP without claiming server cleanup.
struct Work {
    id: Arc<AtomicBool>,
    cancel: watch::Receiver<bool>,
    binding: Binding,
    endpoint: Arc<Endpoint>,
    before: ReadyEvidence,
    request: Request,
}
impl Drop for Work {
    fn drop(&mut self) { self.id.store(true, Ordering::Release); }
}
enum Reply { Probe(Readiness), Generate(Measurement, String) }

impl Work {
    async fn execute(&mut self) -> io::Result<Reply> {
        if *self.cancel.borrow() { return Err(io::Error::other("model I/O cancelled")); }
        let endpoint = &self.endpoint;
        let request = &self.request;
        let cancel = &mut self.cancel;
        tokio::select! {
            biased;
            _ = cancel.changed() => Err(io::Error::other("model I/O cancelled")),
            result = async {
                match request {
                    Request::Probe => {
                        let ready = tokio::time::timeout(Duration::from_secs(8), endpoint.ready_once())
                            .await.map_err(|_| io::Error::other("readiness deadline"))??;
                        Ok(Reply::Probe(ready))
                    }
                    Request::Generate(r) => {
                        let mut output = String::new();
                        let value = endpoint.generate_reviewed(&r.workload, r.budget, |event| {
                            if let ai_runtime::StreamEvent::Text { content } = event {
                                if content.len() > MAX_OUTPUT_BYTES.saturating_sub(output.len()) {
                                    return Err(io::Error::other("model output limit"));
                                }
                                output.push_str(&content);
                            }
                            Ok(())
                        }).await?;
                        Ok(Reply::Generate(value, output))
                    }
                }
            } => result,
        }
    }
}

fn operation_for(view: &View, participant: Participant, ready: bool, issued: bool) -> Option<Operation> {
    let node = view.nodes.iter().find(|n| n.participant == participant)?;
    if view.phase == Phase::StartingCoordinator && node.state == NodeState::Starting && !ready {
        Some(Operation::Probe)
    } else if view.phase == Phase::Running && node.state == NodeState::Ready && ready && !issued
        && view.placement_evidence.is_some_and(|d| d != [0; 32])
        && view.nodes.iter().all(|n| n.state == NodeState::Ready) {
        Some(Operation::Generate)
    } else {
        None
    }
}

impl<S: Backend> LocalService<S> {
    fn begin_io(&mut self, b: Binding, view: &View) -> Result<Option<Work>, JointError> {
        let a = self.active.as_mut().ok_or(JointError::Incomplete)?;
        if a.binding != b || view.id != b.run || a.stopping { return Err(JointError::Drift); }
        if a.model_io.abandoned() { return Err(JointError::Incomplete); }
        if a.model_io.pending.is_some() { return Ok(None); }
        let p = a.launcher.participant();
        let Some(op) = operation_for(view, p, a.model_io.ready.is_some(), a.model_io.issued) else {
            return Ok(None);
        };
        let now = self.backend.clock();
        if now < view.now || now >= b.deadline || now >= p.expires_at
            || !self.backend.authorize_model_io(b, view, op) {
            return Err(JointError::Unauthorized);
        }
        let endpoint = match &a.model_io.ready {
            Some((endpoint, _)) => Arc::clone(endpoint),
            None => self.backend.local_endpoint(b, p).ok_or(JointError::Unauthorized)?,
        };
        let child = a.child.as_mut().ok_or(JointError::Incomplete)?;
        let Some(before) = a.launcher.endpoint_snapshot(child, &endpoint, now)
            .map_err(|_| JointError::Incomplete)? else {
            return if op == Operation::Probe { Ok(None) } else { Err(JointError::Incomplete) };
        };
        if a.model_io.ready.as_ref().is_some_and(|(_, prior)| !before.follows(prior)) {
            return Err(JointError::Drift);
        }
        let request = match op {
            Operation::Probe => Request::Probe,
            Operation::Generate => {
                let r = self.backend.local_inference_request(b, view).ok_or(JointError::Unauthorized)?;
                if r.budget.is_zero() || r.budget > Duration::from_secs(1800)
                    || a.launcher.verify_workload(&r.workload).is_err() {
                    return Err(JointError::Drift);
                }
                // Consume before await. Failure/cancellation cannot retry.
                a.model_io.issued = true;
                Request::Generate(r)
            }
        };
        let id = Arc::new(AtomicBool::new(false));
        let (cancel, receiver) = watch::channel(false);
        a.model_io.pending = Some(Pending { id: Arc::clone(&id), cancel });
        Ok(Some(Work { id, cancel: receiver, binding: b, endpoint, before, request }))
    }

    fn finish_io(&mut self, view: &View, work: &Work, reply: io::Result<Reply>)
        -> Result<Progress, JointError> {
        let a = self.active.as_mut().ok_or(JointError::Incomplete)?;
        let b = work.binding;
        let op = work.request.operation();
        if a.binding != b || view.id != b.run || a.stopping
            || !a.model_io.pending.as_ref().is_some_and(|p| Arc::ptr_eq(&p.id, &work.id))
            || *work.cancel.borrow() {
            return Err(JointError::Drift);
        }
        // Do not remove pending until complete acceptance. All error paths
        // leave it abandoned when Work drops, and the caller fences the run.
        let p = a.launcher.participant();
        let now = self.backend.clock();
        let expected = operation_for(view, p, a.model_io.ready.is_some(),
            if op == Operation::Generate { false } else { a.model_io.issued });
        if expected != Some(op) || now < view.now || now >= b.deadline || now >= p.expires_at
            || !self.backend.authorize_model_io(b, view, op) {
            return Err(JointError::Unauthorized);
        }
        let child = a.child.as_mut().ok_or(JointError::Incomplete)?;
        let after = a.launcher.endpoint_snapshot(child, &work.endpoint, now)
            .map_err(|_| JointError::Incomplete)?.ok_or(JointError::Incomplete)?;
        if !after.follows(&work.before) || !self.backend.accept_local_sample(b, &after.sample()) {
            return Err(JointError::Unauthorized);
        }
        let progress = match (op, reply.map_err(|_| JointError::Incomplete)?) {
            (Operation::Probe, Reply::Probe(Readiness::Pending)) => Progress::Pending,
            (Operation::Probe, Reply::Probe(Readiness::Ready)) => {
                if !self.backend.accept_model_probe(b, &after) { return Err(JointError::Unauthorized); }
                a.model_io.ready = Some((Arc::clone(&work.endpoint), after));
                Progress::Ready
            }
            (Operation::Generate, Reply::Generate(measurement, output)) => {
                let Request::Generate(request) = &work.request else { return Err(JointError::Drift); };
                if a.launcher.verify_workload(&request.workload).is_err()
                    || !request.workload.accepts_usage(&measurement) {
                    return Err(JointError::Drift);
                }
                let proof = InferenceEvidence::from_snapshots(work.before, after, measurement)
                    .map_err(|_| JointError::Incomplete)?;
                if !self.backend.accept_inference(b, &proof, &output) {
                    return Err(JointError::Unauthorized);
                }
                let quality = a.launcher.accept_quality(&a.quality_review, &proof, &output)
                    .map_err(|_| JointError::Unauthorized)?;
                // Backend receives the actual proof digest before it may
                // submit the F20 Completion event.
                if !self.backend.accept_quality(b, quality.quality()) {
                    return Err(JointError::Unauthorized);
                }
                a.quality = Some(quality);
                a.model_io.measured = true;
                Progress::Measured
            }
            _ => return Err(JointError::Drift),
        };
        a.sample = Some(after.sample());
        a.model_io.pending = None;
        Ok(progress)
    }
}

impl<S: Backend, B: Adapter> Recovery<StoreHost<NodePhysical<LocalService<S>>>, B> {
    /// Explicit live I/O step through the existing shared adapter handle.
    /// Despite the handle's historical name, this method accepts only an
    /// unfenced active Joint trial. Stop-only drain never calls it.
    ///
    /// Lock, validate F19 grants and F20 view, capture owned work; release
    /// all mutex guards before await; relock and revalidate the same ticket,
    /// live authority and actual process. The ordinary supervisor must
    /// continue its polling/heartbeat/deadline loop independently.
    pub async fn drive_local_io_once(&self, ticket: Ticket) -> Result<Progress, JointError> {
        let mut work = {
            let mut c = self.core.lock().map_err(|_| JointError::Incomplete)?;
            if c.blocked || c.active.as_ref().map(Active::ticket) != Some(ticket) {
                return Err(JointError::Drift);
            }
            let Core { manifest, active, host, .. } = &mut *c;
            let Some(Active::Joint(run)) = active.as_ref() else { return Err(JointError::Drift); };
            let b = run.binding;
            let view = run.view()?;
            // Ordinary F20 polling owns cleanup, including successful
            // completion. Do not start HTTP or demand live leases after
            // the journal enters its stop-only lifecycle.
            if matches!(view.phase, Phase::Stopping | Phase::Terminal) {
                return Ok(Progress::Idle);
            }
            if !host.live(*manifest, b, &view) { return Err(JointError::Unauthorized); }
            match host.physical.service.begin_io(b, &view) {
                Ok(Some(work)) => work,
                Ok(None) => return Ok(Progress::Idle),
                Err(e) => {
                    c.blocked = true;
                    return Err(e);
                }
            }
        };
        let reply = work.execute().await;
        let mut c = self.core.lock().map_err(|_| JointError::Incomplete)?;
        if c.blocked || c.active.as_ref().map(Active::ticket) != Some(ticket) {
            return Err(JointError::Drift);
        }
        let Core { manifest, active, host, .. } = &mut *c;
        let Some(Active::Joint(run)) = active.as_mut() else { return Err(JointError::Drift); };
        let b = run.binding;
        let view = run.view()?;
        let result = if b != work.binding || !host.live(*manifest, b, &view) {
            Err(JointError::Unauthorized)
        } else {
            host.physical.service.finish_io(&view, &work, reply)
        };
        if result.is_err() {
            let _ = Core::<StoreHost<NodePhysical<LocalService<S>>>, B>::stop_joint(run, host);
            c.blocked = true;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc_supervisor::{Fence, NodeView, RunId};
    #[test]
    fn generation_requires_ready_verified_placement_and_one_shot() {
        let id = RunId { incarnation: 1, job: 2 };
        let p = Participant { fence: Fence { run: id, node: 1, peer_epoch: 1, generation: 1 },
            reservation: [2; 32], data: None, expires_at: 100 };
        let mut view = View { id, phase: Phase::StartingCoordinator, end: None, now: 1,
            nodes: vec![NodeView { participant: p, state: NodeState::Starting, last_pulse: 1,
                sequence: 0, ready_evidence: None, absence: None }],
            placement_evidence: None, completion_evidence: None };
        assert_eq!(operation_for(&view,p,false,false), Some(Operation::Probe));
        view.phase = Phase::Running;
        view.nodes[0].state = NodeState::Ready;
        assert_eq!(operation_for(&view,p,true,false), None);
        view.placement_evidence = Some([3;32]);
        assert_eq!(operation_for(&view,p,true,false), Some(Operation::Generate));
        assert_eq!(operation_for(&view,p,true,true), None);
        assert_eq!(operation_for(&view,p,false,false), None);
        view.phase = Phase::Stopping;
        assert_eq!(operation_for(&view,p,true,false), None);
    }
    #[test]
    fn cancellation_and_abandoned_operation_are_distinct_from_completion() {
        let id = Arc::new(AtomicBool::new(false));
        let (cancel, receiver) = watch::channel(false);
        let mut state = IoState { pending: Some(Pending { id: Arc::clone(&id), cancel }),
            ..IoState::default() };
        assert!(!state.abandoned());
        id.store(true, Ordering::Release);
        assert!(state.abandoned());
        state.cancel();
        assert!(*receiver.borrow());
        assert!(!state.measured());
    }
}
