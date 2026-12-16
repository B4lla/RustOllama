//! Bind an experimental layer run to the real F20 durable supervisor.
//! This is an opt-in host integration, not a process launcher or lease issuer.
use super::{Authority, Error as ReceiptError, Observation, collect_layer, present};
use crate::{
    distributed::{Cleanup, RunReceipt},
    rpc_journal::{self, DispatchUnconfirmed, Event, Journal},
    rpc_supervisor::{self as rpc, End, Intent, NodeState, Phase, Quality, RunId, Spec, View},
};
use ai_performance::experiments::campaign::{
    Kind, Manifest, adapter::Ticket, collector::Raw, runner::Phase as StepPhase,
};
use std::path::Path;

pub mod adapter;

#[derive(Debug)]
pub enum Error {
    Drift,
    Unauthorized,
    Incomplete,
    Published,
    Journal(rpc_journal::Error),
    Receipt(ReceiptError),
}

impl From<rpc_journal::Error> for Error {
    fn from(value: rpc_journal::Error) -> Self {
        Self::Journal(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub ticket: Ticket,
    pub run: RunId,
    /// Same host clock as the F20 policy, journal and F24 observations.
    pub deadline: u64,
}

/// The daemon authenticates the existing F24 reservation against all F20
/// participants, grants and actual cleanup. Never allocate a second ledger.
pub trait HostAuthority: Authority {
    fn authorize(&mut self, manifest: Manifest, binding: Binding, spec: &Spec) -> bool;
    fn live(&mut self, manifest: Manifest, binding: Binding, view: &View) -> bool;
    fn verify_terminal(
        &mut self,
        manifest: Manifest,
        binding: Binding,
        view: &View,
        receipt: &RunReceipt,
        quality: Quality,
        observation: &Observation,
    ) -> bool;
}

pub struct JointLayer {
    journal: Journal,
    manifest: Manifest,
    binding: Binding,
    limits: crate::distributed::Limits,
    completion: Option<(RunReceipt, Quality)>,
    published: bool,
}

impl JointLayer {
    /// Start a new durable F20 journal only for an already authorized F24
    /// candidate ticket. Recovery must use the existing F20 stop-only path;
    /// this constructor never opens a previous journal.
    pub fn begin(
        root: &Path,
        manifest: Manifest,
        binding: Binding,
        spec: Spec,
        now: u64,
        authority: &mut impl HostAuthority,
    ) -> Result<Self, Error> {
        Self::validate(manifest, binding, &spec, now)?;
        if !authority.authorize(manifest, binding, &spec) {
            return Err(Error::Unauthorized);
        }
        let limits = spec.policy.placement_limits;
        let journal = Journal::begin(root, spec, now)?;
        Ok(Self {
            journal,
            manifest,
            binding,
            limits,
            completion: None,
            published: false,
        })
    }

    fn validate(manifest: Manifest, binding: Binding, spec: &Spec, now: u64) -> Result<(), Error> {
        let t = binding.ticket;
        if manifest.key.kind != Kind::Layer
            || manifest.custom_stage
            || !matches!(
                t.step.phase,
                StepPhase::WarmupCandidate | StepPhase::Candidate(_) | StepPhase::Soak
            )
            || t.step.variant != manifest.key.variant
            || t.step.temperature != manifest.temperature
            || t.step.sequence == 0
            || ![t.execution, t.reservation, t.step.campaign, t.step.work]
                .into_iter()
                .all(present)
            || spec.id != binding.run
            || spec.workload.model != manifest.key.model
            || spec.workload.runtime_revision != manifest.key.runtime
            || spec.workload.configuration != t.step.work
            || spec.policy.run_deadline > binding.deadline
            || now >= binding.deadline
        {
            return Err(Error::Drift);
        }
        spec.validate(now)
            .map_err(|e| Error::Journal(rpc_journal::Error::Supervisor(e)))
    }

    /// The F20 RunStore has already persisted the exact admission and opened
    /// the journal. Do not start a parallel journal or reissue the reservation.
    #[cfg(unix)]
    fn from_admitted(
        manifest: Manifest,
        binding: Binding,
        spec: &Spec,
        journal: Journal,
        now: u64,
    ) -> Result<Self, Error> {
        Self::validate(manifest, binding, spec, now)?;
        let view = journal.view()?;
        if view.id != binding.run
            || view.phase != Phase::Preparing
            || view.nodes.len() != spec.participants.len()
            || view
                .nodes
                .iter()
                .any(|n| !spec.participants.contains(&n.participant))
        {
            return Err(Error::Drift);
        }
        Ok(Self {
            journal,
            manifest,
            binding,
            limits: spec.policy.placement_limits,
            completion: None,
            published: false,
        })
    }

    pub fn view(&self) -> Result<View, Error> {
        Ok(self.journal.view()?)
    }

    /// The callback is the trusted host dispatcher, not a peer callback.
    /// F20 commits intents before dispatch. Revocation never prevents cleanup.
    pub fn drive(
        &mut self,
        now: u64,
        authority: &mut impl HostAuthority,
        dispatch: impl FnMut(Intent) -> Result<(), DispatchUnconfirmed>,
    ) -> Result<rpc_journal::DriveReport, Error> {
        self.gate(now, authority)?;
        Ok(self.journal.drive(now, dispatch)?)
    }

    fn gate(&mut self, now: u64, authority: &mut impl HostAuthority) -> Result<(), Error> {
        let view = self.journal.view()?;
        if !matches!(view.phase, Phase::Stopping | Phase::Terminal)
            && (now >= self.binding.deadline || !authority.live(self.manifest, self.binding, &view))
        {
            self.journal.event(Event::Cancel, now)?;
        }
        Ok(())
    }

    /// Host-authenticated lifecycle events. Completion has its own entry point
    /// so the exact pre-cleanup receipt cannot be replaced after the fact.
    pub fn event(&mut self, event: Event<'_>, now: u64) -> Result<(), Error> {
        if matches!(&event, Event::Finished { .. }) {
            return Err(Error::Drift);
        }
        Ok(self.journal.event(event, now)?)
    }

    pub fn record_completion(
        &mut self,
        receipt: RunReceipt,
        quality: Quality,
        now: u64,
    ) -> Result<(), Error> {
        if self.completion.is_some() || now >= self.binding.deadline {
            return Err(Error::Drift);
        }
        self.journal.event(
            Event::Finished {
                receipt: &receipt,
                quality,
            },
            now,
        )?;
        self.completion = Some((receipt, quality));
        Ok(())
    }

    /// No Raw evidence until durable terminal success and positive cleanup
    /// for every participant. The pre-cleanup receipt stays immutable.
    /// A failed verification never publishes or implicitly releases anything.
    pub fn collect(
        &mut self,
        observation: Observation,
        authority: &mut impl HostAuthority,
    ) -> Result<Option<Raw>, Error> {
        if self.published {
            return Err(Error::Published);
        }
        let view = self.journal.view()?;
        if view.phase != Phase::Terminal {
            return Ok(None);
        }
        if view.end != Some(End::Completed) {
            return Err(Error::Incomplete);
        }
        let (receipt, quality) = self.completion.as_ref().ok_or(Error::Incomplete)?;
        let t = self.binding.ticket;
        if view.id != self.binding.run
            || receipt.id != view.id.job
            || view.completion_evidence != Some(receipt.evidence)
            || view.placement_evidence != Some(receipt.placement.evidence)
            || receipt.cleanup != Cleanup::Unconfirmed
            || observation.step != t.step
            || observation.ticket_execution != t.execution
            || observation.reservation != t.reservation
            || observation.quality_evidence != quality.evidence
            || !quality.accepted
            || observation.observed_at < view.now
            || observation.observed_at >= self.binding.deadline
            || view.nodes.is_empty()
            || view.nodes.iter().any(|n| {
                n.state != NodeState::Absent
                    || n.absence.is_none_or(|a| {
                        a.fence != n.participant.fence
                            || a.reservation != n.participant.reservation
                            || a.data != n.participant.data
                    })
            })
        {
            return Err(Error::Drift);
        }
        if !authority.live(self.manifest, self.binding, &view)
            || !authority.verify_terminal(
                self.manifest,
                self.binding,
                &view,
                receipt,
                *quality,
                &observation,
            )
        {
            return Err(Error::Unauthorized);
        }
        let mut cleaned = receipt.clone();
        cleaned.cleanup = Cleanup::ConfirmedByHost;
        let raw = collect_layer(self.manifest, &cleaned, observation, self.limits, authority)
            .map_err(Error::Receipt)?;
        self.published = true;
        Ok(Some(raw))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::distributed::{self as dist, Placement};
    use crate::f24_receipts::tests::{d, fixture};
    use std::{fs, os::unix::fs::PermissionsExt};

    struct Host(bool);
    impl Authority for Host {
        fn verify(&mut self, _: Manifest, _: &RunReceipt, _: &Observation) -> bool {
            self.0
        }
    }
    impl HostAuthority for Host {
        fn authorize(&mut self, _: Manifest, _: Binding, _: &Spec) -> bool {
            self.0
        }
        fn live(&mut self, _: Manifest, _: Binding, _: &View) -> bool {
            self.0
        }
        fn verify_terminal(
            &mut self,
            _: Manifest,
            _: Binding,
            _: &View,
            _: &RunReceipt,
            _: Quality,
            _: &Observation,
        ) -> bool {
            self.0
        }
    }

    fn spec(r: &RunReceipt) -> Spec {
        let id = RunId {
            incarnation: 7,
            job: r.id,
        };
        let mut expected = r.placement.clone();
        expected.evidence = d(50);
        let participants = (1..=2)
            .map(|node| rpc::Participant {
                fence: rpc::Fence {
                    run: id,
                    node,
                    peer_epoch: 1,
                    generation: node,
                },
                reservation: d(50 + node as u8),
                expires_at: 115,
                data: (node == 2).then_some(rpc::DataGrant {
                    link: 1,
                    route_evidence: d(19),
                    grant: d(54),
                    isolation_review: d(55),
                }),
            })
            .collect();
        Spec {
            id,
            workload: r.workload,
            expected,
            participants,
            policy: rpc::Policy {
                start_deadline: 90,
                run_deadline: 120,
                heartbeat_ttl: 30,
                placement_limits: dist::Limits {
                    devices: 4,
                    ranges: 8,
                    links: 2,
                },
                quality_policy: d(56),
            },
        }
    }

    fn binding(o: &Observation, s: &Spec) -> Binding {
        Binding {
            ticket: Ticket {
                step: o.step,
                execution: o.ticket_execution,
                reservation: o.reservation,
            },
            run: s.id,
            deadline: 120,
        }
    }

    fn ready(p: rpc::Participant) -> rpc::Ready {
        rpc::Ready {
            fence: p.fence,
            reservation: p.reservation,
            data: p.data,
            runtime_revision: d(5),
            protocol_revision: d(17),
            process_evidence: d(60 + p.fence.node as u8),
            data_ready_evidence: p.data.map(|_| d(65)),
        }
    }

    fn absent(p: rpc::Participant) -> rpc::Absence {
        rpc::Absence {
            fence: p.fence,
            reservation: p.reservation,
            data: p.data,
            process_absence: d(70 + p.fence.node as u8),
            data_closed: p.data.map(|_| d(75)),
            reservation_release: d(80 + p.fence.node as u8),
        }
    }

    fn root() -> Result<tempfile::TempDir, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        Ok(dir)
    }

    fn running(
        dir: &Path,
        m: Manifest,
        r: &RunReceipt,
        o: &Observation,
        s: &Spec,
    ) -> Result<JointLayer, Error> {
        let mut h = Host(true);
        let mut run = JointLayer::begin(dir, m, binding(o, s), s.clone(), 70, &mut h)?;
        assert_eq!(run.drive(71, &mut h, |_| Ok(()))?.observations.len(), 1);
        run.event(Event::Ready(ready(s.participants[1])), 72)?;
        assert_eq!(run.drive(73, &mut h, |_| Ok(()))?.observations.len(), 1);
        run.event(Event::Ready(ready(s.participants[0])), 74)?;
        let placement: Placement = r.placement.clone();
        run.event(Event::Placement(placement), 75)?;
        Ok(run)
    }

    #[test]
    fn terminal_cleanup_and_exact_ticket_required() -> Result<(), String> {
        let dir = root()?;
        let (m, mut r, o) = fixture(false);
        r.cleanup = Cleanup::Unconfirmed;
        let s = spec(&r);
        let mut run = running(dir.path(), m, &r, &o, &s).map_err(|e| format!("{e:?}"))?;
        let q = Quality {
            policy: s.policy.quality_policy,
            evidence: o.quality_evidence,
            accepted: true,
        };
        let mut h = Host(true);
        run.record_completion(r, q, 76)
            .map_err(|e| format!("{e:?}"))?;
        assert!(
            run.collect(o.clone(), &mut h)
                .map_err(|e| format!("{e:?}"))?
                .is_none()
        );
        run.drive(77, &mut h, |_| Ok(()))
            .map_err(|e| format!("{e:?}"))?;
        run.event(Event::Absent(absent(s.participants[0])), 78)
            .map_err(|e| format!("{e:?}"))?;
        assert!(
            run.collect(o.clone(), &mut h)
                .map_err(|e| format!("{e:?}"))?
                .is_none()
        );
        run.event(Event::Absent(absent(s.participants[1])), 79)
            .map_err(|e| format!("{e:?}"))?;
        let mut wrong = o.clone();
        wrong.reservation = d(99);
        assert!(matches!(run.collect(wrong, &mut h), Err(Error::Drift)));
        assert!(matches!(
            run.collect(o.clone(), &mut Host(false)),
            Err(Error::Unauthorized)
        ));
        let raw = run
            .collect(o.clone(), &mut h)
            .map_err(|e| format!("{e:?}"))?
            .ok_or("missing terminal result")?;
        assert_eq!(raw.committed_tokens, 5);
        assert!(raw.receipt.cleanup_confirmed);
        assert!(matches!(run.collect(o, &mut h), Err(Error::Published)));
        Ok(())
    }

    use ai_performance::{
        experiments::campaign::{
            adapter::{Adapter, Poll, StartError},
            runner::Step,
        },
        transport::Digest,
    };
    use std::{cell::RefCell, collections::VecDeque, path::PathBuf, rc::Rc};

    struct Scripted {
        root: PathBuf,
        now: u64,
        spec: Spec,
        observation: Observation,
        events: VecDeque<adapter::HostEvent>,
        dispatched: Rc<RefCell<Vec<Intent>>>,
    }
    impl Authority for Scripted {
        fn verify(&mut self, _: Manifest, _: &RunReceipt, _: &Observation) -> bool {
            true
        }
    }
    impl HostAuthority for Scripted {
        fn authorize(&mut self, _: Manifest, _: Binding, _: &Spec) -> bool {
            true
        }
        fn live(&mut self, _: Manifest, _: Binding, _: &View) -> bool {
            true
        }
        fn verify_terminal(
            &mut self,
            _: Manifest,
            _: Binding,
            _: &View,
            _: &RunReceipt,
            _: Quality,
            _: &Observation,
        ) -> bool {
            true
        }
    }
    impl adapter::Host for Scripted {
        fn clock(&mut self) -> u64 {
            self.now += 1;
            self.now
        }
        fn prepare(
            &mut self,
            _: Manifest,
            step: Step,
            reservation: Digest,
        ) -> Result<adapter::Prepared, StartError> {
            if step != self.observation.step || reservation != self.observation.reservation {
                return Err(StartError::NoEffect);
            }
            Ok(adapter::Prepared {
                root: self.root.clone(),
                binding: binding(&self.observation, &self.spec),
                spec: self.spec.clone(),
            })
        }
        fn dispatch(&mut self, _: Binding, intent: Intent) -> Result<(), DispatchUnconfirmed> {
            self.dispatched.borrow_mut().push(intent);
            Ok(())
        }
        fn next_event(
            &mut self,
            _: Binding,
        ) -> Result<Option<adapter::HostEvent>, DispatchUnconfirmed> {
            Ok(self.events.pop_front())
        }
        fn observation(
            &mut self,
            _: Binding,
            _: &View,
        ) -> Result<Option<Observation>, DispatchUnconfirmed> {
            let mut o = self.observation.clone();
            o.observed_at = self.now;
            Ok(Some(o))
        }
    }

    struct Baseline {
        starts: Rc<RefCell<u32>>,
        ticket: Option<Ticket>,
    }
    impl Adapter for Baseline {
        fn start(&mut self, step: Step, reservation: Digest) -> Result<Ticket, StartError> {
            *self.starts.borrow_mut() += 1;
            let ticket = Ticket {
                step,
                reservation,
                execution: d(41),
            };
            self.ticket = Some(ticket);
            Ok(ticket)
        }
        fn poll(&mut self, ticket: Ticket) -> Poll {
            if self.ticket != Some(ticket) {
                return Poll::Unknown;
            }
            let (m, r, mut o) = fixture(true);
            o.step = ticket.step;
            o.ticket_execution = ticket.execution;
            o.reservation = ticket.reservation;
            match collect_layer(
                m,
                &r,
                o,
                crate::f24_receipts::tests::limits(),
                &mut Host(true),
            ) {
                Ok(raw) => Poll::Finished(Box::new(raw)),
                Err(_) => Poll::Unknown,
            }
        }
        fn request_stop(&mut self, _: Ticket) {}
    }

    #[test]
    fn layer_adapter_routes_baseline_and_candidate_without_fallback() -> Result<(), String> {
        let dir = root()?;
        let (m, mut r, mut o) = fixture(false);
        o.step.sequence = 2;
        r.cleanup = Cleanup::Unconfirmed;
        let s = spec(&r);
        let q = Quality {
            policy: s.policy.quality_policy,
            evidence: o.quality_evidence,
            accepted: true,
        };
        let events = VecDeque::from([
            adapter::HostEvent::Lifecycle(Event::Ready(ready(s.participants[1]))),
            adapter::HostEvent::Lifecycle(Event::Ready(ready(s.participants[0]))),
            adapter::HostEvent::Lifecycle(Event::Placement(r.placement.clone())),
            adapter::HostEvent::Completion {
                receipt: Box::new(r),
                quality: q,
            },
            adapter::HostEvent::Lifecycle(Event::Absent(absent(s.participants[0]))),
            adapter::HostEvent::Lifecycle(Event::Absent(absent(s.participants[1]))),
        ]);
        let dispatched = Rc::new(RefCell::new(Vec::new()));
        let starts = Rc::new(RefCell::new(0));
        let host = Scripted {
            root: dir.path().to_path_buf(),
            now: 69,
            spec: s,
            observation: o.clone(),
            events,
            dispatched: Rc::clone(&dispatched),
        };
        let (mut driver, recovery) = adapter::LayerAdapter::new(
            m,
            host,
            Baseline {
                starts: Rc::clone(&starts),
                ticket: None,
            },
        )
        .map_err(|e| format!("{e:?}"))?;
        let (_, _, baseline) = fixture(true);
        let bt = driver
            .start(baseline.step, d(42))
            .map_err(|e| format!("{e:?}"))?;
        assert!(matches!(driver.poll(bt), Poll::Finished(raw) if raw.strategy.is_none()));
        assert_eq!(*starts.borrow(), 1);
        assert!(dispatched.borrow().is_empty());
        let ticket = driver
            .start(o.step, o.reservation)
            .map_err(|e| format!("{e:?}"))?;
        assert!(dispatched.borrow().is_empty());
        assert!(recovery.drain(ticket).is_err());
        let wrong = Ticket {
            reservation: d(99),
            ..ticket
        };
        assert_eq!(driver.poll(wrong), Poll::Unknown);
        assert!(dispatched.borrow().is_empty());
        for _ in 0..5 {
            assert_eq!(driver.poll(ticket), Poll::Pending);
        }
        assert!(matches!(driver.poll(ticket), Poll::Finished(raw)
            if raw.committed_tokens == 5 && raw.receipt.cleanup_confirmed));
        assert_eq!(*starts.borrow(), 1);
        assert_eq!(
            dispatched
                .borrow()
                .iter()
                .filter(|i| matches!(i, Intent::Start { .. }))
                .count(),
            2
        );
        assert_eq!(driver.poll(ticket), Poll::Unknown);
        assert_eq!(
            driver.start(o.step, o.reservation),
            Err(StartError::NoEffect)
        );
        Ok(())
    }

    #[test]
    fn layer_adapter_recovery_remains_stop_only_after_outer_fence() -> Result<(), String> {
        let dir = root()?;
        let (m, r, o) = fixture(false);
        let s = spec(&r);
        let dispatched = Rc::new(RefCell::new(Vec::new()));
        let events = VecDeque::from([
            adapter::HostEvent::Lifecycle(Event::Absent(absent(s.participants[0]))),
            adapter::HostEvent::Lifecycle(Event::Absent(absent(s.participants[1]))),
        ]);
        let host = Scripted {
            root: dir.path().to_path_buf(),
            now: 69,
            spec: s,
            observation: o.clone(),
            events,
            dispatched: Rc::clone(&dispatched),
        };
        let (mut driver, recovery) = adapter::LayerAdapter::new(
            m,
            host,
            Baseline {
                starts: Rc::new(RefCell::new(0)),
                ticket: None,
            },
        )
        .map_err(|e| format!("{e:?}"))?;
        let ticket = driver
            .start(o.step, o.reservation)
            .map_err(|e| format!("{e:?}"))?;
        driver.request_stop(ticket);
        assert_eq!(driver.poll(ticket), Poll::Unknown);
        assert!(recovery.drain(ticket).map_err(|e| format!("{e:?}"))?);
        assert!(recovery.drain(ticket).map_err(|e| format!("{e:?}"))?);
        assert!(
            dispatched
                .borrow()
                .iter()
                .all(|i| matches!(i, Intent::Stop { .. }))
        );
        assert_eq!(driver.start(o.step, d(99)), Err(StartError::Unknown));
        Ok(())
    }

    #[test]
    fn revoked_authority_dispatches_only_stop_intents() -> Result<(), String> {
        let dir = root()?;
        let (m, r, o) = fixture(false);
        let s = spec(&r);
        let mut h = Host(true);
        let mut run = JointLayer::begin(dir.path(), m, binding(&o, &s), s, 70, &mut h)
            .map_err(|e| format!("{e:?}"))?;
        let report = run
            .drive(71, &mut Host(false), |intent| {
                assert!(matches!(intent, Intent::Stop { .. }));
                Ok(())
            })
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(report.observations.len(), 2);
        assert_eq!(report.view.end, Some(End::Cancelled));
        Ok(())
    }
}
