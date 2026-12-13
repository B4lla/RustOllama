//! F12/F13/F14 provider telemetry contract. Read-only observations, never
//! authorization, spend, account rotation, credit reset or quota enforcement.
//! A trusted version-pinned decoder supplies metadata; no raw payload retained.
use crate::lifecycle::Digest;
use crate::{
    AccountKey, Billing, BucketId, NegotiationId, Scope, ThreadBinding, ThreadId, TokenUsage,
};
use ai_domain::{EvidenceId, Observation, RunId, Support};
use std::collections::HashSet;

const MAX_BUCKETS: usize = 32;
const MAX_TTL_MS: u64 = 3_600_000;
const MAX_OBSERVATIONS: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Identity,
    Unsupported,
    Evidence,
    Sequence,
    Limit,
    Clock,
}

/// These are thread statistics, not totals for the run associated with
/// the notification. Last may be the most recent model call, not the turn.
/// The decoder preserves provider-defined semantics and provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSnapshot {
    pub thread: ThreadId,
    pub run: RunId,
    pub revision: NegotiationId,
    pub billing: Billing,
    pub observed_ms: u64,
    pub evidence: EvidenceId,
    pub thread_total: TokenUsage,
    pub last_reported: TokenUsage,
    pub cached_input: Observation<u64>,
    pub reasoning_output: Observation<u64>,
    pub model_context_window: Observation<u64>,
}

/// Provider-reported percentage, not a token counter or monetary amount.
/// The provider may report exhausted or over-limit windows above 100%.
/// Unknown, unavailable, and zero must remain distinct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PercentWindow {
    pub bucket: BucketId,
    pub used_percent: Observation<u64>,
    pub duration_minutes: Observation<u64>,
    pub reset_unix_ms: Observation<u64>,
}

/// A complete authoritative snapshot of one exact account routing context.
/// Sparse updates cannot be merged into another snapshot. The host decoder
/// must verify source identity even when the vendor response omits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaSnapshot {
    pub account: AccountKey,
    pub scope: Scope,
    pub revision: NegotiationId,
    pub native_identity: Digest,
    pub billing: Billing,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub complete: bool,
    pub windows: Vec<PercentWindow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Unknown,
    Fresh,
    Stale,
}

fn reported_or_unknown(value: &Observation<u64>) -> bool {
    matches!(
        value,
        Observation::Reported { .. } | Observation::Unknown | Observation::NotApplicable
    )
}
fn reported(value: &Observation<u64>) -> Option<u64> {
    match value {
        Observation::Reported { value, .. } => Some(*value),
        _ => None,
    }
}
fn valid_tokens(t: &TokenUsage) -> bool {
    [&t.input, &t.output, &t.total]
        .into_iter()
        .all(reported_or_unknown)
}

/// One ledger per admitted run. It stores only the latest snapshots,
/// with a bounded evidence replay set. Historical storage is the host's job.
pub struct Ledger {
    thread: ThreadBinding,
    run: RunId,
    tokens: Option<TokenSnapshot>,
    quota: Option<QuotaSnapshot>,
    seen: HashSet<EvidenceId>,
    last_clock: Option<u64>,
    last_token_ms: Option<u64>,
    last_quota_ms: Option<u64>,
}
impl Ledger {
    pub fn new(thread: ThreadBinding, run: RunId) -> Self {
        Self {
            thread,
            run,
            tokens: None,
            quota: None,
            seen: HashSet::new(),
            last_clock: None,
            last_token_ms: None,
            last_quota_ms: None,
        }
    }
    pub fn tokens(&self) -> Option<&TokenSnapshot> {
        self.tokens.as_ref()
    }
    pub fn quota(&self) -> Option<&QuotaSnapshot> {
        self.quota.as_ref()
    }

    fn check(
        &self,
        now: u64,
        observed: u64,
        evidence: &EvidenceId,
        last: Option<u64>,
    ) -> Result<(), Error> {
        if self.last_clock.is_some_and(|t| now < t) || observed > now {
            return Err(Error::Clock);
        }
        if last.is_some_and(|t| observed < t) || self.seen.contains(evidence) {
            return Err(Error::Sequence);
        }
        if self.seen.len() >= MAX_OBSERVATIONS {
            return Err(Error::Limit);
        }
        Ok(())
    }
    fn record(&mut self, now: u64, evidence: EvidenceId) {
        self.last_clock = Some(now);
        self.seen.insert(evidence);
    }

    pub fn accept_tokens(&mut self, now: u64, snapshot: TokenSnapshot) -> Result<(), Error> {
        let binding = self.thread.binding();
        if &snapshot.thread != self.thread.id()
            || snapshot.run != self.run
            || &snapshot.revision != binding.revision()
            || snapshot.billing != binding.billing()
        {
            return Err(Error::Identity);
        }
        if binding.capabilities().token_usage != Support::Supported {
            return Err(Error::Unsupported);
        }
        self.check(
            now,
            snapshot.observed_ms,
            &snapshot.evidence,
            self.last_token_ms,
        )?;
        if !valid_tokens(&snapshot.thread_total)
            || !valid_tokens(&snapshot.last_reported)
            || ![
                &snapshot.cached_input,
                &snapshot.reasoning_output,
                &snapshot.model_context_window,
            ]
            .into_iter()
            .all(reported_or_unknown)
        {
            return Err(Error::Evidence);
        }
        // No arithmetic on last/total/cache/reasoning: their exact meanings
        // are provider-specific. Never sum them or infer money/plan usage.
        self.record(now, snapshot.evidence.clone());
        self.last_token_ms = Some(snapshot.observed_ms);
        self.tokens = Some(snapshot);
        Ok(())
    }

    pub fn accept_quota(
        &mut self,
        now: u64,
        verified_identity: Digest,
        snapshot: QuotaSnapshot,
    ) -> Result<(), Error> {
        let b = self.thread.binding();
        if snapshot.account != b.selection().account
            || snapshot.scope != b.selection().scope
            || &snapshot.revision != b.revision()
            || snapshot.billing != b.billing()
            || verified_identity == [0; 32]
            || snapshot.native_identity != verified_identity
        {
            return Err(Error::Identity);
        }
        if b.capabilities().rate_windows != Support::Supported {
            return Err(Error::Unsupported);
        }
        self.check(
            now,
            snapshot.observed_ms,
            &snapshot.evidence,
            self.last_quota_ms,
        )?;
        if snapshot.expires_ms <= now
            || snapshot
                .expires_ms
                .checked_sub(snapshot.observed_ms)
                .is_none_or(|ttl| ttl == 0 || ttl > MAX_TTL_MS)
        {
            return Err(Error::Clock);
        }
        if snapshot.windows.len() > MAX_BUCKETS {
            return Err(Error::Limit);
        }
        // Sparse/unknown updates invalidate old data rather than fabricate a
        // full current view. An empty complete snapshot means unavailable.
        if !snapshot.complete && !snapshot.windows.is_empty() {
            return Err(Error::Evidence);
        }
        let mut buckets = HashSet::new();
        for window in &snapshot.windows {
            if !buckets.insert(&window.bucket) {
                return Err(Error::Evidence);
            }
            if ![
                &window.used_percent,
                &window.duration_minutes,
                &window.reset_unix_ms,
            ]
            .into_iter()
            .all(reported_or_unknown)
            {
                return Err(Error::Evidence);
            }
            if reported(&window.duration_minutes) == Some(0) {
                return Err(Error::Evidence);
            }
            if b.capabilities().reset_time != Support::Supported
                && reported(&window.reset_unix_ms).is_some()
            {
                return Err(Error::Unsupported);
            }
        }
        self.record(now, snapshot.evidence.clone());
        self.last_quota_ms = Some(snapshot.observed_ms);
        self.quota = if snapshot.complete && !snapshot.windows.is_empty() {
            Some(snapshot)
        } else {
            None
        };
        Ok(())
    }

    /// Keep observation ordering and replay protection even on loss.
    /// No automatic re-fetch or retry through another account.
    pub fn invalidate_quota(&mut self) {
        self.quota = None;
    }

    /// Freshness expires at the observed TTL or at the specific reset,
    /// whichever comes first. A reset is not proof of renewed quota.
    pub fn freshness(&self, bucket: &BucketId, now: u64) -> Freshness {
        let Some(snapshot) = &self.quota else {
            return Freshness::Unknown;
        };
        let Some(window) = snapshot.windows.iter().find(|w| &w.bucket == bucket) else {
            return Freshness::Unknown;
        };
        if now < snapshot.observed_ms
            || now >= snapshot.expires_ms
            || reported(&window.reset_unix_ms).is_some_and(|reset| now >= reset)
        {
            return Freshness::Stale;
        }
        Freshness::Fresh
    }

    /// A reported observation may be unavailable even in a fresh window.
    /// Return an explicit conservative UI projection, not an inferred quota.
    pub fn used_percent(&self, bucket: &BucketId, now: u64) -> Option<u64> {
        if self.freshness(bucket, now) != Freshness::Fresh {
            return None;
        }
        let window = self
            .quota
            .as_ref()?
            .windows
            .iter()
            .find(|w| &w.bucket == bucket)?;
        reported(&window.used_percent)
    }
}

/// Convert the explicitly documented Unix-second field using checked
/// arithmetic. Do not silently reinterpret milliseconds or negative values.
pub fn unix_seconds_to_ms(seconds: u64) -> Result<u64, Error> {
    seconds.checked_mul(1000).ok_or(Error::Limit)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{
        AccountId, AccountSnapshot, AccountState, Binding, Capabilities, Mode, ModelId, Negotiated,
        ProviderId, Selection, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, Version, WorkspaceId};
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn obs(value: u64) -> Observation<u64> {
        Observation::Reported {
            value,
            evidence: ev("reported"),
        }
    }
    fn setup() -> Ledger {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let key = AccountKey {
            owner,
            provider: ProviderId::parse("provider").unwrap(),
            account: AccountId::parse("account").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: key.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 10000,
        };
        let n = Negotiated {
            account: key.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("revision").unwrap(),
            contract: Version::V1,
            valid_until_ms: 10000,
            capabilities: Capabilities {
                agent: Support::Supported,
                token_usage: Support::Supported,
                rate_windows: Support::Supported,
                reset_time: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(
            Selection {
                scope,
                account: key,
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &a,
            &n,
            0,
        )
        .unwrap();
        let t =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        Ledger::new(t, RunId::parse("run").unwrap())
    }
    fn tokens(l: &Ledger, name: &str, time: u64) -> TokenSnapshot {
        TokenSnapshot {
            thread: l.thread.id().clone(),
            run: l.run.clone(),
            revision: l.thread.binding().revision().clone(),
            billing: Billing::Subscription,
            observed_ms: time,
            evidence: ev(name),
            thread_total: TokenUsage {
                input: obs(1000),
                output: obs(100),
                total: Observation::Unknown,
            },
            last_reported: TokenUsage {
                input: obs(50),
                output: Observation::Unknown,
                total: Observation::Unknown,
            },
            cached_input: obs(20),
            reasoning_output: Observation::Unknown,
            model_context_window: obs(2000),
        }
    }
    fn quota(l: &Ledger, name: &str, time: u64) -> QuotaSnapshot {
        let b = l.thread.binding();
        QuotaSnapshot {
            account: b.selection().account.clone(),
            scope: b.selection().scope.clone(),
            revision: b.revision().clone(),
            native_identity: [2; 32],
            billing: b.billing(),
            observed_ms: time,
            expires_ms: 100,
            evidence: ev(name),
            complete: true,
            windows: vec![
                PercentWindow {
                    bucket: BucketId::parse("primary").unwrap(),
                    used_percent: obs(115),
                    duration_minutes: obs(300),
                    reset_unix_ms: obs(90),
                },
                PercentWindow {
                    bucket: BucketId::parse("secondary").unwrap(),
                    used_percent: Observation::Unknown,
                    duration_minutes: obs(10080),
                    reset_unix_ms: Observation::Unknown,
                },
            ],
        }
    }
    #[test]
    fn token_thread_total_and_last_are_not_added_or_relabelled() {
        let mut l = setup();
        let s = tokens(&l, "one", 1);
        l.accept_tokens(1, s.clone()).unwrap();
        assert_eq!(l.tokens(), Some(&s));
        assert_eq!(l.tokens().unwrap().thread_total.total, Observation::Unknown);
        let mut next = tokens(&l, "two", 2);
        next.last_reported.input = obs(0);
        l.accept_tokens(2, next.clone()).unwrap();
        assert_eq!(l.tokens(), Some(&next));
    }
    #[test]
    fn foreign_and_estimated_tokens_rejected_without_state_change() {
        let mut l = setup();
        let mut s = tokens(&l, "one", 1);
        s.run = RunId::parse("foreign").unwrap();
        assert_eq!(l.accept_tokens(1, s), Err(Error::Identity));
        let mut s = tokens(&l, "one", 1);
        s.cached_input = Observation::Estimated {
            value: 7,
            method: ev("guess"),
        };
        assert_eq!(l.accept_tokens(1, s), Err(Error::Evidence));
        assert!(l.tokens().is_none());
    }
    #[test]
    fn exact_account_scope_revision_and_native_identity_required() {
        let mut l = setup();
        let q = quota(&l, "q", 1);
        assert_eq!(l.accept_quota(1, [9; 32], q.clone()), Err(Error::Identity));
        let mut other = q.clone();
        other.account.account = AccountId::parse("other").unwrap();
        assert_eq!(l.accept_quota(1, [2; 32], other), Err(Error::Identity));
        let mut other = q.clone();
        other.revision = NegotiationId::parse("other").unwrap();
        assert_eq!(l.accept_quota(1, [2; 32], other), Err(Error::Identity));
        l.accept_quota(1, [2; 32], q).unwrap();
    }
    #[test]
    fn unknown_and_over_limit_preserved_reset_does_not_restore_quota() {
        let mut l = setup();
        let q = quota(&l, "q", 1);
        let p = q.windows[0].bucket.clone();
        let s = q.windows[1].bucket.clone();
        l.accept_quota(1, [2; 32], q).unwrap();
        assert_eq!(l.used_percent(&p, 89), Some(115));
        assert_eq!(l.used_percent(&s, 89), None);
        assert_eq!(l.freshness(&p, 90), Freshness::Stale);
        assert_eq!(l.used_percent(&p, 90), None);
        assert_eq!(l.freshness(&s, 100), Freshness::Stale);
    }
    #[test]
    fn complete_snapshot_replaces_not_merges_and_unknown_clears() {
        let mut l = setup();
        let q = quota(&l, "q", 1);
        let secondary = q.windows[1].bucket.clone();
        l.accept_quota(1, [2; 32], q).unwrap();
        let mut next = quota(&l, "q2", 2);
        next.windows.truncate(1);
        l.accept_quota(2, [2; 32], next).unwrap();
        assert_eq!(l.freshness(&secondary, 2), Freshness::Unknown);
        let mut unknown = quota(&l, "q3", 3);
        unknown.complete = false;
        unknown.windows.clear();
        l.accept_quota(3, [2; 32], unknown).unwrap();
        assert!(l.quota().is_none());
    }
    #[test]
    fn stale_replay_and_duplicate_windows_rejected() {
        let mut l = setup();
        let q = quota(&l, "q", 2);
        l.accept_quota(2, [2; 32], q.clone()).unwrap();
        l.invalidate_quota();
        assert_eq!(l.accept_quota(3, [2; 32], q), Err(Error::Sequence));
        let old = quota(&l, "old", 1);
        assert_eq!(l.accept_quota(3, [2; 32], old), Err(Error::Sequence));
        let mut dup = quota(&l, "dup", 3);
        dup.windows.push(dup.windows[0].clone());
        assert_eq!(l.accept_quota(3, [2; 32], dup), Err(Error::Evidence));
        assert!(l.quota().is_none());
    }
    #[test]
    fn invalid_timestamps_and_seconds_overflow_rejected() {
        let mut l = setup();
        let q = quota(&l, "future", 5);
        assert_eq!(l.accept_quota(4, [2; 32], q), Err(Error::Clock));
        let mut q = quota(&l, "expiry", 1);
        q.expires_ms = 1;
        assert_eq!(l.accept_quota(1, [2; 32], q), Err(Error::Clock));
        assert_eq!(unix_seconds_to_ms(123), Ok(123000));
        assert_eq!(unix_seconds_to_ms(u64::MAX), Err(Error::Limit));
    }
}
