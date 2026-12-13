//! F22 one-shot auxiliary dispatch and result delivery, independent of SDK.
//! The host supplies authenticated placement, timing, memory, quality and
//! cleanup evidence. Neither a capture nor these digests proves OS ownership.
use crate::accelerator::{CacheState, Digest, Key, Outcome, Quality, Receipt};
use crate::accelerator_session::{self, Fence, Launch, PoolCoordinator, State, Terminal};
use crate::auxiliary_task::{self, Output, Prepared};
use sha2::{Digest as Hash, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Binding,
    Evidence,
    Deadline,
    NotCompleted,
    Auxiliary(auxiliary_task::Error),
    Session(accelerator_session::Error),
}

impl From<accelerator_session::Error> for Error {
    fn from(error: accelerator_session::Error) -> Self {
        Self::Session(error)
    }
}

/// A non-cloneable attempt grant. Exclusive access to the cooperating pool
/// is retained during the invocation. Dropping it leaves the claim occupied;
/// an external owner must reconcile, not assume the runtime is absent.
pub struct Ticket<'a> {
    pool: &'a mut PoolCoordinator,
    launch: Launch,
    workload: Digest,
    claimed_at: u64,
}

impl<'a> Ticket<'a> {
    pub fn claim(
        pool: &'a mut PoolCoordinator,
        launch: Launch,
        prepared: &Prepared,
        now: u64,
    ) -> Result<Self, Error> {
        prepared.check_key(launch.key).map_err(Error::Auxiliary)?;
        pool.claim_dispatch(launch, prepared.workload(), now)?;
        Ok(Self {
            pool,
            launch,
            workload: prepared.workload(),
            claimed_at: now,
        })
    }

    /// Failure/unknown child status is not a cleanup receipt. A lost attempt
    /// stays quarantined until positive external reconciliation.
    pub fn fail(self) -> Result<(), Error> {
        self.pool.lost(self.launch.fence, self.claimed_at)?;
        Ok(())
    }

    /// An explicit stop remains a cancellation even if later cleanup evidence
    /// describes a runtime failure. Never permit a fallback for this reason.
    #[cfg(any(feature = "native-probe-lab", test))]
    pub(crate) fn cancelled(self) -> Result<(), Error> {
        self.pool
            .cancel_attempt(self.launch.fence, self.claimed_at)?;
        self.pool.lost(self.launch.fence, self.claimed_at)?;
        Ok(())
    }

    pub fn workload(&self) -> Digest {
        self.workload
    }

    #[cfg(any(feature = "native-probe-lab", test))]
    pub(crate) fn record(
        self,
        output: Output,
        capture: Digest,
        cache: CacheState,
    ) -> Result<Captured, Error> {
        if output.effective() != self.launch.key
            || output.workload() != self.workload
            || capture == [0; 32]
        {
            self.fail()?;
            return Err(Error::Binding);
        }
        Ok(Captured {
            launch: self.launch,
            workload: self.workload,
            claimed_at: self.claimed_at,
            capture,
            cache,
            output,
        })
    }
}

/// The adapter's checked result, still not a completed scheduler task.
/// There is no Clone or public constructor and no automatic publication.
#[derive(Debug)]
pub struct Captured {
    launch: Launch,
    workload: Digest,
    claimed_at: u64,
    capture: Digest,
    cache: CacheState,
    output: Output,
}

/// Independently authenticated host review of the exact attempt and capture.
/// Times use the coordinator's clock; elapsed_ns includes the reviewed
/// invocation interval, not just SDK infer time. Peak covers the whole pool
/// demand of this attempt. Evidence digests must identify real observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompletionReview {
    pub fence: Fence,
    pub key: Key,
    pub workload: Digest,
    pub capture: Digest,
    pub cache: CacheState,
    pub started_at: u64,
    pub observed_at: u64,
    pub elapsed_ns: u64,
    pub shared_peak_bytes: u64,
    pub placement_evidence: Digest,
    pub cleanup_evidence: Digest,
    pub memory_evidence: Digest,
    pub quality: Quality,
}

impl Captured {
    pub fn fence(&self) -> Fence {
        self.launch.fence
    }

    pub fn capture_sha256(&self) -> Digest {
        self.capture
    }

    /// For an authorized quality reviewer, not a completed user/job result.
    pub fn review_output(&self) -> &Output {
        &self.output
    }

    /// Publish only once the coordinator accepts completion. Rejected
    /// evidence does not release the reservation. A cancellation or deadline
    /// with positive cleanup may finish the session but never expose output.
    /// The caller can retire a terminal attempt separately.
    pub fn publish(
        self,
        pool: &mut PoolCoordinator,
        review: CompletionReview,
        now: u64,
    ) -> Result<Output, Error> {
        let request = pool.request_for(self.launch.fence.incarnation)?;
        if review.fence != self.launch.fence
            || review.key != self.launch.key
            || review.workload != self.workload
            || request.workload != self.workload
            || review.capture != self.capture
            || review.cache != self.cache
            || review.quality.policy != request.policy
        {
            return Err(Error::Binding);
        }
        if [
            review.placement_evidence,
            review.cleanup_evidence,
            review.memory_evidence,
            review.quality.evidence,
        ]
        .contains(&[0; 32])
            || review.started_at < self.claimed_at
            || review.started_at >= self.launch.deadline
            || review.observed_at < review.started_at
            || review.observed_at > now
            || now - review.observed_at > request.max_age
            || review.elapsed_ns == 0
            || review.shared_peak_bytes == 0
        {
            return Err(Error::Evidence);
        }

        // This is a host-attested placement timestamp, not an assumption
        // based on successful helper exit. A state change/clock conflict
        // rejects rather than replaying a start notification.
        match pool.state() {
            Some(State::Starting(launch)) if launch == self.launch => {
                pool.started(review.fence, review.key, review.started_at)?;
            }
            Some(State::Running(launch) | State::Stopping(launch)) if launch == self.launch => {}
            _ => return Err(Error::Binding),
        }

        let mut hash = Sha256::new();
        hash.update(b"rustollama:auxiliary-completion-review:v1\0");
        hash.update(review.key.digest().map_err(|_| Error::Binding)?);
        hash.update(review.fence.incarnation.to_be_bytes());
        hash.update(review.fence.job.to_be_bytes());
        hash.update([review.fence.attempt]);
        for digest in [
            review.workload,
            review.capture,
            review.placement_evidence,
            review.cleanup_evidence,
            review.memory_evidence,
            review.quality.policy,
            review.quality.evidence,
        ] {
            hash.update(digest);
        }
        for value in [
            review.started_at,
            review.observed_at,
            review.elapsed_ns,
            review.shared_peak_bytes,
        ] {
            hash.update(value.to_be_bytes());
        }
        hash.update([
            u8::from(review.quality.accepted),
            match review.cache {
                CacheState::Cold => 1,
                CacheState::Warm => 2,
            },
        ]);
        pool.report(
            review.fence,
            Receipt {
                requested: review.key,
                effective: Some(self.output.effective()),
                workload: review.workload,
                quality: Some(Quality {
                    evidence: hash.finalize().into(),
                    ..review.quality
                }),
                outcome: Outcome::Completed,
                cleanup_confirmed: true,
                observed_at: review.observed_at,
                elapsed_ns: review.elapsed_ns,
                cache: review.cache,
                shared_peak_bytes: Some(review.shared_peak_bytes),
            },
            now,
        )?;
        if pool.terminal() != Some(Terminal::Completed) {
            return Err(Error::NotCompleted);
        }
        Ok(self.output)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::accelerator::{Backend, Device, Format, Observation, SharedBudget, Support, Task};
    use crate::accelerator_routing::{Candidate, Catalog, PeakReview, Plan};
    use crate::accelerator_session::MemoryObservation;
    use crate::auxiliary_task::{Decision, ModelSpec, OutputSpec};

    fn fixture() -> (PoolCoordinator, Launch, Prepared) {
        let model = ModelSpec {
            model: [1; 32],
            source: [2; 32],
            conversion: [3; 32],
            precision: [4; 32],
            tokenizer: [5; 32],
            provenance: [6; 32],
            adapter_options: [7; 32],
            format: Format::OpenVinoIr,
            vocabulary: 100,
            max_tokens: 8,
            pad_token: 0,
            output: OutputSpec::Classification { classes: 2 },
        };
        let key = Key {
            node: 1,
            device_id: [8; 32],
            device: Device::IntelNpu,
            backend: Backend::OpenVinoGenAi,
            format: Format::OpenVinoIr,
            model: model.model,
            runtime: [9; 32],
            driver: [10; 32],
            configuration: model.configuration().unwrap(),
            task: Task::Classification,
        };
        let prepared = Prepared::new(model, key, &[&[1]]).unwrap();
        let workload = prepared.workload();
        let pool_id = [11; 32];
        let routes = [Candidate {
            observation: Observation {
                key,
                detected: true,
                support: Support::Verified,
                observed_at: 10,
                evidence: [12; 32],
            },
            peak: Some(PeakReview {
                key,
                workload,
                pool: pool_id,
                bytes: 40,
                evidence: [13; 32],
                observed_at: 10,
            }),
            memory: Some(MemoryObservation {
                node: 1,
                pool: pool_id,
                evidence: [14; 32],
                observed_at: 10,
                budget: SharedBudget {
                    budget_bytes: 100,
                    reserve_bytes: 20,
                    margin_bytes: 10,
                    active: false,
                },
            }),
        }];
        let mut pool = PoolCoordinator::new(1, pool_id).unwrap();
        let launch = Catalog::new(&routes)
            .unwrap()
            .begin_auxiliary(
                &mut pool,
                1,
                Plan {
                    job: 1,
                    workload,
                    policy: [15; 32],
                    deadline: 100,
                    attempt_timeout: 20,
                    max_age: 10,
                    primary: key,
                    fallback: None,
                },
                &prepared,
                11,
            )
            .unwrap();
        (pool, launch, prepared)
    }

    fn capture(pool: &mut PoolCoordinator, launch: Launch, prepared: &Prepared) -> Captured {
        let output = prepared.finish(launch.key, &[0.0, 1.0]).unwrap();
        Ticket::claim(pool, launch, prepared, 12)
            .unwrap()
            .record(output, [16; 32], CacheState::Cold)
            .unwrap()
    }

    fn review(launch: Launch, prepared: &Prepared) -> CompletionReview {
        CompletionReview {
            fence: launch.fence,
            key: launch.key,
            workload: prepared.workload(),
            capture: [16; 32],
            cache: CacheState::Cold,
            started_at: 13,
            observed_at: 14,
            elapsed_ns: 1_000,
            shared_peak_bytes: 35,
            placement_evidence: [17; 32],
            cleanup_evidence: [18; 32],
            memory_evidence: [19; 32],
            quality: Quality {
                policy: [15; 32],
                evidence: [20; 32],
                accepted: true,
            },
        }
    }

    #[test]
    fn cancellation_of_another_attempt_does_not_mutate_active_session() {
        let (mut pool, launch, prepared) = fixture();
        let captured = capture(&mut pool, launch, &prepared);
        let wrong = Fence {
            attempt: 2,
            ..launch.fence
        };
        assert_eq!(
            pool.cancel_attempt(wrong, 13),
            Err(accelerator_session::Error::Stale)
        );
        assert_eq!(pool.state(), Some(State::Starting(launch)));
        assert!(
            captured
                .publish(&mut pool, review(launch, &prepared), 14)
                .is_ok()
        );
    }

    #[test]
    fn exact_attempt_cancel_never_delivers_capture() {
        let (mut pool, launch, prepared) = fixture();
        let captured = capture(&mut pool, launch, &prepared);
        assert_eq!(
            pool.cancel_attempt(launch.fence, 13),
            Ok(accelerator_session::Action::Stop(launch.fence))
        );
        assert_eq!(
            captured.publish(&mut pool, review(launch, &prepared), 14),
            Err(Error::NotCompleted)
        );
        assert_eq!(pool.terminal(), Some(Terminal::Cancelled));
    }

    #[test]
    fn reviewed_reconciliation_requires_exact_recent_independent_evidence() {
        use crate::accelerator_session::AbsenceReview;
        let (mut pool, launch, prepared) = fixture();
        Ticket::claim(&mut pool, launch, &prepared, 12)
            .unwrap()
            .fail()
            .unwrap();
        let proof = AbsenceReview {
            launch,
            workload: prepared.workload(),
            observed_at: 13,
            process_tree: [21; 32],
            driver_release: [22; 32],
            pool_release: [23; 32],
        };
        for bad in [
            AbsenceReview {
                workload: [99; 32],
                ..proof
            },
            AbsenceReview {
                process_tree: [0; 32],
                ..proof
            },
            AbsenceReview {
                driver_release: [0; 32],
                ..proof
            },
            AbsenceReview {
                pool_release: [0; 32],
                ..proof
            },
            AbsenceReview {
                observed_at: 11,
                ..proof
            },
            AbsenceReview {
                observed_at: 15,
                ..proof
            },
        ] {
            assert!(pool.reconcile_review(bad, 14).is_err());
            assert_eq!(pool.state(), Some(State::Uncertain(launch)));
        }
        assert_eq!(pool.retire(1, 14), Err(accelerator_session::Error::Busy));
        let evidence = pool.reconcile_review(proof, 14).unwrap();
        assert_ne!(evidence, [0; 32]);
        assert_eq!(pool.terminal(), Some(Terminal::ReconciledUnknown));
        assert!(pool.reconcile_review(proof, 14).is_err());
        assert_eq!(pool.retire(1, 15), Ok(Terminal::ReconciledUnknown));
    }

    #[test]
    fn one_claim_per_attempt_and_dropping_does_not_release() {
        let (mut pool, launch, prepared) = fixture();
        {
            let _ticket = Ticket::claim(&mut pool, launch, &prepared, 12).unwrap();
        }
        assert!(matches!(
            Ticket::claim(&mut pool, launch, &prepared, 13),
            Err(Error::Session(accelerator_session::Error::Busy))
        ));
        assert_eq!(pool.state(), Some(State::Starting(launch)));
        assert_eq!(pool.retire(1, 13), Err(accelerator_session::Error::Busy));
    }

    #[test]
    fn failure_quarantines_even_before_start_confirmation() {
        let (mut pool, launch, prepared) = fixture();
        Ticket::claim(&mut pool, launch, &prepared, 12)
            .unwrap()
            .fail()
            .unwrap();
        assert_eq!(pool.state(), Some(State::Uncertain(launch)));
        assert_eq!(pool.retire(1, 13), Err(accelerator_session::Error::Busy));
    }

    #[test]
    fn substituted_workload_cannot_claim() {
        let (mut pool, launch, prepared) = fixture();
        let other = Prepared::new(prepared.model_spec(), launch.key, &[&[2]]).unwrap();
        assert!(matches!(
            Ticket::claim(&mut pool, launch, &other, 12),
            Err(Error::Session(accelerator_session::Error::Evidence))
        ));
        assert!(Ticket::claim(&mut pool, launch, &prepared, 12).is_ok());
    }

    #[test]
    fn reviewed_output_is_published_only_after_completion() {
        let (mut pool, launch, prepared) = fixture();
        let captured = capture(&mut pool, launch, &prepared);
        assert_eq!(pool.state(), Some(State::Starting(launch)));
        let output = captured
            .publish(&mut pool, review(launch, &prepared), 14)
            .unwrap();
        assert_eq!(output.decision(), &Decision::Classes(vec![1]));
        assert_eq!(pool.terminal(), Some(Terminal::Completed));
        assert_eq!(pool.retire(1, 15), Ok(Terminal::Completed));
    }

    #[test]
    fn bad_capture_or_missing_cleanup_never_publishes() {
        for missing_cleanup in [false, true] {
            let (mut pool, launch, prepared) = fixture();
            let captured = capture(&mut pool, launch, &prepared);
            let mut proof = review(launch, &prepared);
            if missing_cleanup {
                proof.cleanup_evidence = [0; 32];
            } else {
                proof.capture = [99; 32];
            }
            assert!(captured.publish(&mut pool, proof, 14).is_err());
            assert_eq!(pool.state(), Some(State::Starting(launch)));
        }
    }

    #[test]
    fn cancellation_and_deadline_do_not_publish_valid_output() {
        let (mut pool, launch, prepared) = fixture();
        let captured = capture(&mut pool, launch, &prepared);
        pool.cancel(1, 13).unwrap();
        assert_eq!(
            captured.publish(&mut pool, review(launch, &prepared), 14),
            Err(Error::NotCompleted)
        );
        assert_eq!(pool.terminal(), Some(Terminal::Cancelled));

        let (mut pool, launch, prepared) = fixture();
        let captured = capture(&mut pool, launch, &prepared);
        let mut proof = review(launch, &prepared);
        proof.observed_at = launch.deadline;
        assert_eq!(
            captured.publish(&mut pool, proof, launch.deadline),
            Err(Error::NotCompleted)
        );
        assert_eq!(pool.terminal(), Some(Terminal::Deadline));
    }
}
