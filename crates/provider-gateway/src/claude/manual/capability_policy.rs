//! Honest, bounded presentation for the manual Claude surface under A2.
//! No provider discovery, native event decoder, command injection or SDK call.
use super::Verified;
use crate::{AccountKey, Scope};
use ai_domain::{EvidenceId, Support};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    InteractiveCli,
    Model,
    Effort,
    Mcp,
    Hooks,
    Plugins,
    Skills,
    Subagents,
    NativePermissions,
    Context,
    Compact,
    Usage,
    SubscriptionLimits,
    Resume,
    StructuredEvents,
    Cancel,
}
impl Feature {
    pub const ALL: [Self; 16] = [
        Self::InteractiveCli,
        Self::Model,
        Self::Effort,
        Self::Mcp,
        Self::Hooks,
        Self::Plugins,
        Self::Skills,
        Self::Subagents,
        Self::NativePermissions,
        Self::Context,
        Self::Compact,
        Self::Usage,
        Self::SubscriptionLimits,
        Self::Resume,
        Self::StructuredEvents,
        Self::Cancel,
    ];
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Unknown,
    NativeHumanOnly,
    ProviderUnsupported,
    BlockedByPolicy,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    OfficialInteractiveCli,
    AgentSdk,
    HeadlessCli,
    BillableApi,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeObservation {
    pub account: AccountKey,
    pub scope: Scope,
    pub release: String,
    pub feature: Feature,
    pub support: Support,
    pub evidence: EvidenceId,
    pub observed_at_ms: u64,
    pub valid_until_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub feature: Feature,
    pub availability: Availability,
    pub rustollama_automation: bool,
    pub measured_telemetry: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Scope,
    Evidence,
    Duplicate,
    Expired,
    Limit,
    Sequence,
    Blocked,
}
/// Host-authenticated observations scoped to a specific release and account.
/// Evidence refers to native UI observation, not a credential or provider ID.
pub struct Catalog {
    verified: Verified,
    observations: Vec<NativeObservation>,
    seen: Vec<EvidenceId>,
    last_now: u64,
    invalidated: bool,
}
impl Catalog {
    pub fn new(verified: Verified, now: u64) -> Result<Self, Error> {
        verified.check(now).map_err(|_| Error::Expired)?;
        if verified.account.key.provider.as_str() != "claude" {
            return Err(Error::Scope);
        }
        Ok(Self {
            verified,
            observations: Vec::new(),
            seen: Vec::new(),
            last_now: now,
            invalidated: false,
        })
    }
    fn check(&self, o: &NativeObservation, now: u64) -> Result<(), Error> {
        if self.invalidated {
            return Err(Error::Blocked);
        }
        if now < self.last_now {
            return Err(Error::Sequence);
        }
        if self.verified.check(now).is_err()
            || o.observed_at_ms > now
            || now >= o.valid_until_ms
            || o.observed_at_ms < self.verified.observed_at_ms
            || o.valid_until_ms > self.verified.valid_until_ms
        {
            return Err(Error::Expired);
        }
        if o.account != self.verified.account.key
            || o.scope != self.verified.account.scope
            || o.release != self.verified.target.release()
        {
            return Err(Error::Scope);
        }
        if [
            &self.verified.official_binary,
            &self.verified.permitted_interactive_use,
            &self.verified.subscription_no_extra_charge,
            &self.verified.effective_config_review,
            &self.verified.workspace_review,
        ]
        .contains(&&o.evidence)
            || self.seen.contains(&o.evidence)
        {
            return Err(Error::Evidence);
        }
        Ok(())
    }
    pub fn record(&mut self, o: NativeObservation, now: u64) -> Result<(), Error> {
        self.check(&o, now)?;
        if self.seen.len() >= 256 {
            return Err(Error::Limit);
        }
        let evidence = o.evidence.clone();
        if let Some(pos) = self
            .observations
            .iter()
            .position(|p| p.feature == o.feature)
        {
            if o.observed_at_ms <= self.observations[pos].observed_at_ms {
                return Err(Error::Duplicate);
            }
            self.observations[pos] = o;
        } else {
            if self.observations.len() >= Feature::ALL.len() {
                return Err(Error::Limit);
            }
            self.observations.push(o);
        }
        self.seen.push(evidence);
        self.last_now = now;
        Ok(())
    }
    /// Drop all support observations on configuration, entitlement or identity
    /// drift. Never reuse support from a different account or CLI version.
    pub fn invalidate(&mut self, current: &Verified, now: u64) -> Result<(), Error> {
        if self.invalidated {
            return Err(Error::Blocked);
        }
        if now < self.last_now {
            self.observations.clear();
            self.invalidated = true;
            return Err(Error::Sequence);
        }
        self.last_now = now;
        if current != &self.verified || current.check(now).is_err() {
            self.observations.clear();
            self.invalidated = true;
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub fn row(&self, route: Route, feature: Feature, now: u64) -> Row {
        let availability =
            if route != Route::OfficialInteractiveCli || feature == Feature::StructuredEvents {
                Availability::BlockedByPolicy
            } else if self.invalidated || now < self.last_now || self.verified.check(now).is_err() {
                Availability::Unknown
            } else {
                match self.observations.iter().find(|o| {
                    o.feature == feature && o.observed_at_ms <= now && now < o.valid_until_ms
                }) {
                    Some(o) if o.support == Support::Supported => Availability::NativeHumanOnly,
                    Some(o) if o.support == Support::Unsupported => {
                        Availability::ProviderUnsupported
                    }
                    _ => Availability::Unknown,
                }
            };
        Row {
            feature,
            availability,
            rustollama_automation: false,
            measured_telemetry: false,
        }
    }
    pub fn rows(&self, route: Route, now: u64) -> Vec<Row> {
        Feature::ALL
            .iter()
            .map(|f| self.row(route, *f, now))
            .collect()
    }
    /// This does not start anything; use only for presenting the official
    /// native action. Actual process, human consent and budget gates remain.
    pub fn native_action(&self, route: Route, feature: Feature, now: u64) -> Result<(), Error> {
        if self.row(route, feature, now).availability != Availability::NativeHumanOnly {
            return Err(Error::Blocked);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::Target;
    use super::*;
    use crate::{AccountId, AccountSnapshot, AccountState, Billing, ProviderId};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use std::path::PathBuf;
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn verified() -> Verified {
        let root = if cfg!(windows) {
            "C:\\fixture"
        } else {
            "/fixture"
        };
        let owner = OwnerId::parse("owner").unwrap();
        Verified {
            target: Target::new(
                PathBuf::from(root).join("claude"),
                PathBuf::from(root).join("project"),
                "fixture".into(),
                [1; 32],
                [2; 32],
            )
            .unwrap(),
            account: AccountSnapshot {
                key: AccountKey {
                    owner: owner.clone(),
                    provider: ProviderId::parse("claude").unwrap(),
                    account: AccountId::parse("account").unwrap(),
                },
                scope: Scope {
                    owner,
                    workspace: WorkspaceId::parse("workspace").unwrap(),
                    project: None,
                    conversation: ConversationId::parse("chat").unwrap(),
                },
                billing: Billing::Subscription,
                state: AccountState::Active,
                valid_until_ms: 100,
            },
            official_binary: ev("binary"),
            permitted_interactive_use: ev("terms"),
            subscription_no_extra_charge: ev("billing"),
            effective_config_review: ev("config"),
            workspace_review: ev("workspace"),
            observed_at_ms: 1,
            valid_until_ms: 80,
        }
    }
    fn observation(v: &Verified, e: &str, at: u64) -> NativeObservation {
        NativeObservation {
            account: v.account.key.clone(),
            scope: v.account.scope.clone(),
            release: v.target.release().into(),
            feature: Feature::Mcp,
            support: Support::Supported,
            evidence: ev(e),
            observed_at_ms: at,
            valid_until_ms: 50,
        }
    }
    #[test]
    fn replaced_observation_evidence_cannot_be_replayed() {
        let v = verified();
        let mut c = Catalog::new(v.clone(), 1).unwrap();
        c.record(observation(&v, "old", 2), 2).unwrap();
        c.record(observation(&v, "new", 3), 3).unwrap();
        assert_eq!(c.record(observation(&v, "old", 4), 4), Err(Error::Evidence));
    }
    #[test]
    fn drift_permanently_invalidates_incarnation() {
        let v = verified();
        let mut c = Catalog::new(v.clone(), 1).unwrap();
        c.record(observation(&v, "old", 2), 2).unwrap();
        let mut changed = v.clone();
        changed.effective_config_review = ev("changed");
        assert_eq!(c.invalidate(&changed, 3), Err(Error::Scope));
        assert_eq!(
            c.record(observation(&v, "fresh", 4), 4),
            Err(Error::Blocked)
        );
        assert_eq!(
            c.row(Route::OfficialInteractiveCli, Feature::Mcp, 4)
                .availability,
            Availability::Unknown
        );
    }
}
