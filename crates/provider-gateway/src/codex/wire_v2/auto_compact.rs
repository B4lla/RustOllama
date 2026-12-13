//! Native-owned automatic compaction at the reviewed thread/start or resume
//! boundary. No config/value/write, global TOML edits, host auto trigger,
//! context window overrides or inferred occupancy.
use super::threads;
use super::{Decoded, Error, Host, NativeThreadRef, body, checked_id};
use crate::{
    ThreadId,
    codex::ConnectionId,
    compaction as c,
    lifecycle::{Digest, Lease},
};
use ai_domain::{EvidenceId, Observation, Support};
use serde::Deserialize;

const MAX_AGE_MS: u64 = 60_000;

/// The host resolves existing F07b policy layers and independently verifies
/// the model window and ordinary subscription before the operator confirms.
/// No default product threshold is invented.
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub thread_review: EvidenceId,
    pub lease: Lease,
    pub connection: ConnectionId,
    pub thread: ThreadId,
    pub release: Digest,
    pub policy_revision: Digest,
    pub policy: c::Policy,
    pub maximum: Observation<u64>,
    pub configured: Observation<u64>,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub native_threshold_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expected {
    pub threshold: u64,
    pub maximum: u64,
    pub configured: u64,
    pub effective_input: u64,
}
fn reported(v: &Observation<u64>) -> Result<u64, Error> {
    match v {
        Observation::Reported { value, .. } => Ok(*value),
        _ => Err(Error::Unsupported),
    }
}
impl Review {
    pub fn expected(&self) -> Result<Expected, Error> {
        if !matches!(
            self.policy.mode,
            c::Mode::Automatic {
                owner: c::Owner::Native,
                ..
            }
        ) {
            return Err(Error::Unsupported);
        }
        let maximum = reported(&self.maximum)?;
        let configured = reported(&self.configured)?;
        let effective_input = self
            .policy
            .input_limit_for_windows(&self.maximum, &self.configured)
            .map_err(|_| Error::Limit)?
            .ok_or(Error::Unsupported)?;
        let threshold = self
            .policy
            .threshold_for_windows(&self.maximum, &self.configured)
            .map_err(|_| Error::Limit)?
            .ok_or(Error::Unsupported)?;
        Ok(Expected {
            threshold,
            maximum,
            configured,
            effective_input,
        })
    }
    pub(super) fn check(&self, thread: &threads::Review, now: u64) -> Result<Expected, Error> {
        if self.thread_review != thread.evidence
            || self.evidence == thread.evidence
            || self.lease != thread.lease
            || self.connection != thread.connection
            || &self.thread != thread.binding.id()
            || self.release != thread.release
            || self.policy_revision != thread.policy_revision
            || !self.confirmed
            || !self.native_threshold_verified
            || thread.binding.binding().capabilities().compaction != Support::Supported
            || self.observed_ms > now
            || now - self.observed_ms >= MAX_AGE_MS
            || now >= self.expires_ms
            || self.expires_ms > thread.expires_ms
        {
            return Err(Error::Correlation);
        }
        self.expected()
    }
}
/// Exact pinned enum; body_after_prefix has a different meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Total,
    BodyAfterPrefix,
}
/// Independent effective per-thread observation, NOT a global config/read
/// result or an echo of the requested config. Unknown remains unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub native: NativeThreadRef,
    pub threshold: Option<u64>,
    pub scope: Option<Scope>,
    pub configured: Option<u64>,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub effective_thread_verified: bool,
}
impl Effective {
    fn verify(
        &self,
        review: &Review,
        expected: Expected,
        native: &NativeThreadRef,
        thread_evidence: &EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        if &self.native != native
            || self.threshold != Some(expected.threshold)
            || self.scope != Some(Scope::Total)
            || self.configured != Some(expected.configured)
            || !self.effective_thread_verified
            || self.evidence == review.evidence
            || &self.evidence == thread_evidence
            || self.evidence == review.thread_review
            || self.observed_ms > now
            || now - self.observed_ms >= MAX_AGE_MS
            || now >= self.expires_ms
            || self.expires_ms > review.expires_ms
        {
            return Err(Error::Correlation);
        }
        Ok(())
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Profile {
    review: Review,
    expected: Expected,
    initial: Effective,
}
impl Profile {
    pub fn expected(&self) -> Expected {
        self.expected
    }
    pub fn applied(&self) -> c::Applied {
        c::Applied::Trigger(self.expected.threshold)
    }
    pub fn evidence(&self) -> &EvidenceId {
        &self.initial.evidence
    }
    pub fn expires_ms(&self) -> u64 {
        self.review.expires_ms
    }
    pub(super) fn verify(
        review: &Review,
        expected: Expected,
        native: &NativeThreadRef,
        raw: &str,
        evidence: &EvidenceId,
        now: u64,
        host: &mut impl Host,
    ) -> Result<Self, Error> {
        let initial = host.observe_auto_compaction(review, expected, native, raw, now)?;
        initial.verify(review, expected, native, evidence, now)?;
        Ok(Self {
            review: review.clone(),
            expected,
            initial,
        })
    }
    pub(crate) fn revalidate(
        &self,
        native: &NativeThreadRef,
        raw: &str,
        evidence: &EvidenceId,
        now: u64,
        host: &mut impl Host,
    ) -> Result<(), Error> {
        if now >= self.review.expires_ms {
            return Err(Error::Correlation);
        }
        let current =
            host.observe_auto_compaction(&self.review, self.expected, native, raw, now)?;
        current.verify(&self.review, self.expected, native, evidence, now)
    }
}
/// Legacy thread/compacted is informational. It has no item identifier and
/// therefore cannot serve as a count or proof of context reduction.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notice {
    thread_id: String,
    turn_id: String,
}
pub(super) fn notice(line: &str, host: &mut impl Host) -> Result<Decoded, Error> {
    let v: Notice = body(line, true)?;
    Ok(Decoded::ContextCompacted {
        thread: host.thread(checked_id(&v.thread_id)?)?,
        turn: host.turn(checked_id(&v.turn_id)?)?,
    })
}
/// Correlated observation only: not actual tokens saved, not an operation
/// completed by the manual Gate, not a subscription quota or billing event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observations {
    pub completed_items: usize,
    pub legacy_notice_seen: bool,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::lifecycle::WorkerId;
    use ai_domain::RunId;
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn obs(value: u64) -> Observation<u64> {
        Observation::Reported {
            value,
            evidence: ev("window"),
        }
    }
    fn review(threshold: c::Threshold) -> Review {
        Review {
            thread_review: ev("thread-review"),
            lease: Lease {
                worker: WorkerId {
                    epoch: [1; 32],
                    id: 1,
                },
                run: RunId::parse("run").unwrap(),
                deadline_ms: 100,
            },
            connection: ConnectionId::parse("connection").unwrap(),
            thread: ThreadId::parse("thread").unwrap(),
            release: [2; 32],
            policy_revision: [3; 32],
            policy: c::Policy {
                mode: c::Mode::Automatic {
                    owner: c::Owner::Native,
                    threshold,
                },
                reserve_output: 10_000,
                reserve_tools: 5_000,
                cooldown_ms: 1000,
                min_reduction: 1000,
                max_attempts: 2,
            },
            maximum: obs(500_000),
            configured: obs(415_000),
            evidence: ev("review"),
            observed_ms: 1,
            expires_ms: 90,
            confirmed: true,
            native_threshold_verified: true,
        }
    }
    #[test]
    fn threshold_uses_effective_input_and_never_extends_context() {
        let r = review(c::Threshold::Absolute(400_000));
        assert_eq!(
            r.expected().unwrap(),
            Expected {
                threshold: 400_000,
                maximum: 500_000,
                configured: 415_000,
                effective_input: 400_000
            }
        );
        assert!(review(c::Threshold::Absolute(400_001)).expected().is_err());
        assert_eq!(
            review(c::Threshold::Percent(75))
                .expected()
                .unwrap()
                .threshold,
            300_000
        );
    }
    #[test]
    fn unknown_estimated_and_host_owned_policies_never_configure() {
        let mut r = review(c::Threshold::Absolute(400_000));
        r.configured = Observation::Estimated {
            value: 415_000,
            method: ev("estimate"),
        };
        assert_eq!(r.expected(), Err(Error::Unsupported));
        r.configured = Observation::Unknown;
        assert!(r.expected().is_err());
        r.configured = obs(415_000);
        r.policy.mode = c::Mode::Automatic {
            owner: c::Owner::HostBeforeTurn,
            threshold: c::Threshold::Percent(75),
        };
        assert_eq!(r.expected(), Err(Error::Unsupported));
    }
    #[test]
    fn readback_requires_exact_scope_window_identity_and_fresh_evidence() {
        let r = review(c::Threshold::Percent(75));
        let expected = r.expected().unwrap();
        let native = NativeThreadRef::parse("mapped").unwrap();
        let thread_evidence = ev("thread-proof");
        let v = Effective {
            native: native.clone(),
            threshold: Some(300_000),
            scope: Some(Scope::Total),
            configured: Some(415_000),
            evidence: ev("effective"),
            observed_ms: 2,
            expires_ms: 50,
            effective_thread_verified: true,
        };
        assert!(v.verify(&r, expected, &native, &thread_evidence, 3).is_ok());
        let mut different = v.clone();
        different.scope = Some(Scope::BodyAfterPrefix);
        assert!(
            different
                .verify(&r, expected, &native, &thread_evidence, 3)
                .is_err()
        );
        let mut different = v.clone();
        different.threshold = Some(300_001);
        assert!(
            different
                .verify(&r, expected, &native, &thread_evidence, 3)
                .is_err()
        );
        let mut different = v.clone();
        different.effective_thread_verified = false;
        assert!(
            different
                .verify(&r, expected, &native, &thread_evidence, 3)
                .is_err()
        );
        assert!(
            v.verify(&r, expected, &native, &thread_evidence, 50)
                .is_err()
        );
    }
}
