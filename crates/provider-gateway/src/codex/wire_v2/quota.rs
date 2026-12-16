//! Pinned Codex full usage read. Never authorization or permission to spend.
use super::{Host, body, checked_id};
use crate::lifecycle::{Digest, dispatch::transport::Error};
use crate::{
    Billing, BucketId, ThreadBinding,
    telemetry::{self, PercentWindow, QuotaSnapshot},
};
use ai_domain::{EvidenceId, Observation};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt};

const MAX_BUCKETS: usize = 16;
const TTL_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    projection: QuotaSnapshot,
    pub ordinary_usage_allowed: Option<bool>,
    pub available_reset_credits: Option<u64>,
    pub buckets: Vec<Bucket>,
}
impl Snapshot {
    pub fn projection(&self) -> &QuotaSnapshot {
        &self.projection
    }
    /// Host clock must use Unix epoch milliseconds.
    pub fn fresh(&self, now: u64) -> bool {
        now >= self.projection.observed_ms
            && now < self.projection.expires_ms
            && self
                .projection
                .windows
                .iter()
                .all(|w| match &w.reset_unix_ms {
                    Observation::Reported { value, .. } => now < *value,
                    _ => true,
                })
            && self
                .buckets
                .iter()
                .all(|b| b.spend.as_ref().is_none_or(|s| now < s.reset_unix_ms))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub meter: BucketId,
    pub primary: Option<BucketId>,
    pub secondary: Option<BucketId>,
    pub plan_type: Option<String>,
    pub reached: Option<Reached>,
    pub spend_control_reached: Option<bool>,
    pub credits: Option<Credits>,
    pub spend: Option<Spend>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reached {
    RateLimitReached,
    WorkspaceOwnerCreditsDepleted,
    WorkspaceMemberCreditsDepleted,
    WorkspaceOwnerUsageLimitReached,
    WorkspaceMemberUsageLimitReached,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credits {
    pub has_credits: bool,
    pub unlimited: bool,
    pub balance: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Credit,
    Usd,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cap {
    Unlimited,
    Amount(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spend {
    pub unit: Unit,
    pub used: String,
    pub limit: Cap,
    pub remaining_percent: Option<i32>,
    pub reset_unix_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    account_id: Option<String>,
    ordinary_usage_allowed: Option<bool>,
    rate_limit_reset_credits: Option<ResetCredits>,
    rate_limits: WireBucket,
    rate_limits_by_limit_id: Option<Buckets>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetCredits {
    available_count: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireBucket {
    limit_id: Option<String>,
    plan_type: Option<String>,
    primary: Option<Window>,
    secondary: Option<Window>,
    rate_limit_reached_type: Option<Reached>,
    spend_control_reached: Option<bool>,
    credits: Option<WireCredits>,
    individual_limit: Option<WireSpend>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: i32,
    window_duration_mins: Option<i64>,
    resets_at: Option<i64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireCredits {
    has_credits: bool,
    unlimited: bool,
    balance: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSpend {
    #[serde(default)]
    unit: Unit,
    used: String,
    limit: String,
    remaining_percent: i32,
    resets_at: i64,
}
struct Buckets(BTreeMap<String, WireBucket>);
impl<'de> Deserialize<'de> for Buckets {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct MapVisitor;
        impl<'de> Visitor<'de> for MapVisitor {
            type Value = Buckets;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded map of unique rate limit identifiers")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Buckets, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((id, bucket)) = a.next_entry::<String, WireBucket>()? {
                    if values.len() >= MAX_BUCKETS || values.insert(id, bucket).is_some() {
                        return Err(de::Error::custom("duplicate or excessive rate buckets"));
                    }
                }
                Ok(Buckets(values))
            }
        }
        d.deserialize_map(MapVisitor)
    }
}
fn meter(s: &str) -> Result<BucketId, Error> {
    if s.len() > 100 {
        return Err(Error::Limit);
    }
    BucketId::parse(s).map_err(|_| Error::Decode)
}
fn nonnegative(v: i64) -> Result<u64, Error> {
    u64::try_from(v).map_err(|_| Error::Decode)
}
fn reset(v: i64) -> Result<u64, Error> {
    telemetry::unix_seconds_to_ms(nonnegative(v)?).map_err(|_| Error::Limit)
}
fn obs(value: Option<u64>, evidence: &EvidenceId) -> Observation<u64> {
    value.map_or(Observation::Unknown, |value| Observation::Reported {
        value,
        evidence: evidence.clone(),
    })
}
fn decimal(s: String) -> Result<String, Error> {
    if s.len() > 64 {
        return Err(Error::Limit);
    }
    let raw = s.strip_prefix('-').unwrap_or(&s);
    let mut parts = raw.split('.');
    let whole = parts.next().ok_or(Error::Decode)?;
    let fraction = parts.next();
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        || parts.next().is_some()
    {
        return Err(Error::Decode);
    }
    Ok(s)
}
fn window(id: &BucketId, suffix: &str, w: Window, e: &EvidenceId) -> Result<PercentWindow, Error> {
    let bucket =
        BucketId::parse(&format!("codex-{}-{suffix}", id.as_str())).map_err(|_| Error::Decode)?;
    let duration = w.window_duration_mins.map(nonnegative).transpose()?;
    if duration == Some(0) {
        return Err(Error::Decode);
    }
    Ok(PercentWindow {
        bucket,
        used_percent: obs(Some(nonnegative(i64::from(w.used_percent))?), e),
        duration_minutes: obs(duration, e),
        reset_unix_ms: obs(w.resets_at.map(reset).transpose()?, e),
    })
}
fn project(
    response: Response,
    binding: &ThreadBinding,
    identity: Digest,
    now: u64,
    evidence: EvidenceId,
) -> Result<Snapshot, Error> {
    let b = binding.binding();
    if identity == [0; 32]
        || b.billing() != Billing::Subscription
        || b.selection().account.provider.as_str() != "codex"
        || now >= b.valid_until_ms
    {
        return Err(Error::Correlation);
    }
    let buckets = match response.rate_limits_by_limit_id {
        Some(Buckets(buckets)) => buckets,
        None => {
            let id = response
                .rate_limits
                .limit_id
                .clone()
                .unwrap_or_else(|| "legacy".into());
            BTreeMap::from([(id, response.rate_limits)])
        }
    };
    let mut windows = Vec::new();
    let mut details = Vec::new();
    for (key, wire) in buckets {
        let id = meter(&key)?;
        if wire.limit_id.as_ref().is_some_and(|s| s != &key) {
            return Err(Error::Correlation);
        }
        let primary = wire
            .primary
            .map(|w| window(&id, "primary", w, &evidence))
            .transpose()?;
        let secondary = wire
            .secondary
            .map(|w| window(&id, "secondary", w, &evidence))
            .transpose()?;
        let credits = wire
            .credits
            .map(|c| -> Result<Credits, Error> {
                Ok(Credits {
                    has_credits: c.has_credits,
                    unlimited: c.unlimited,
                    balance: c.balance.map(decimal).transpose()?,
                })
            })
            .transpose()?;
        let spend = wire
            .individual_limit
            .map(|s| -> Result<Spend, Error> {
                let limit = if s.limit == "unlimited" {
                    Cap::Unlimited
                } else {
                    Cap::Amount(decimal(s.limit)?)
                };
                let remaining_percent = if limit == Cap::Unlimited {
                    None
                } else {
                    Some(s.remaining_percent)
                };
                Ok(Spend {
                    unit: s.unit,
                    used: decimal(s.used)?,
                    limit,
                    remaining_percent,
                    reset_unix_ms: reset(s.resets_at)?,
                })
            })
            .transpose()?;
        let plan_type = wire
            .plan_type
            .map(|s| {
                meter(&s)?;
                Ok::<_, Error>(s)
            })
            .transpose()?;
        details.push(Bucket {
            meter: id,
            primary: primary.as_ref().map(|w| w.bucket.clone()),
            secondary: secondary.as_ref().map(|w| w.bucket.clone()),
            plan_type,
            reached: wire.rate_limit_reached_type,
            spend_control_reached: wire.spend_control_reached,
            credits,
            spend,
        });
        windows.extend(primary);
        windows.extend(secondary);
    }
    let expires_ms = now
        .checked_add(TTL_MS)
        .ok_or(Error::Limit)?
        .min(b.valid_until_ms);
    let projection = QuotaSnapshot {
        account: b.selection().account.clone(),
        scope: b.selection().scope.clone(),
        revision: b.revision().clone(),
        native_identity: identity,
        billing: b.billing(),
        observed_ms: now,
        expires_ms,
        evidence,
        complete: true,
        windows,
    };
    Ok(Snapshot {
        projection,
        ordinary_usage_allowed: response.ordinary_usage_allowed,
        available_reset_credits: response
            .rate_limit_reset_credits
            .map(|c| nonnegative(c.available_count))
            .transpose()?,
        buckets: details,
    })
}
pub(super) fn decode(
    line: &str,
    binding: &ThreadBinding,
    identity: Digest,
    now: u64,
    host: &mut impl Host,
) -> Result<Snapshot, Error> {
    let response: Response = body(line, false)?;
    let wire_account = response.account_id.as_deref().map(checked_id).transpose()?;
    if identity == [0; 32] || !host.quota_identity_verified(identity, wire_account) {
        return Err(Error::Correlation);
    }
    let evidence = host.quota_read_evidence()?;
    project(response, binding, identity, now, evidence)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{
        AccountId, AccountKey, AccountSnapshot, AccountState, Binding, Capabilities, Mode, ModelId,
        Negotiated, NegotiationId, ProviderId, Scope, Selection, ThreadId, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, Support, Version, WorkspaceId};
    fn binding() -> ThreadBinding {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let key = AccountKey {
            owner,
            provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse("account").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: key.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 100_000,
        };
        let n = Negotiated {
            account: key.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("revision").unwrap(),
            contract: Version::V1,
            valid_until_ms: 100_000,
            capabilities: Capabilities {
                agent: Support::Supported,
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
        ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap()
    }
    fn parse(s: &str) -> Result<Snapshot, Error> {
        project(
            serde_json::from_str(s).map_err(|_| Error::Decode)?,
            &binding(),
            [2; 32],
            1000,
            EvidenceId::parse("quota").unwrap(),
        )
    }
    #[test]
    fn multi_replaces_legacy_and_preserves_over_limit() {
        let q = parse(r#"{"rateLimits":{"primary":{"usedPercent":1}},"rateLimitsByLimitId":{"codex":{"limitId":"codex","primary":{"usedPercent":115,"windowDurationMins":300,"resetsAt":50}},"extra":{"secondary":{"usedPercent":0}}},"ordinaryUsageAllowed":false}"#).unwrap();
        assert_eq!(q.buckets.len(), 2);
        assert_eq!(q.projection.windows.len(), 2);
        assert_eq!(
            q.projection.windows[0].used_percent,
            obs(Some(115), &q.projection.evidence)
        );
        assert_eq!(q.ordinary_usage_allowed, Some(false));
        assert!(q.fresh(49_999));
        assert!(!q.fresh(50_000));
    }
    #[test]
    fn missing_metadata_is_not_zero() {
        let q = parse(r#"{"rateLimits":{"primary":{"usedPercent":0}},"rateLimitsByLimitId":{}}"#)
            .unwrap();
        assert!(q.buckets.is_empty());
        assert_eq!(q.ordinary_usage_allowed, None);
        assert_eq!(q.available_reset_credits, None);
        let q = parse(r#"{"rateLimits":{"primary":{"usedPercent":0}},"rateLimitResetCredits":{"availableCount":0}}"#).unwrap();
        assert_eq!(q.available_reset_credits, Some(0));
        assert_eq!(
            q.projection.windows[0].duration_minutes,
            Observation::Unknown
        );
        assert_eq!(
            q.projection.windows[0].used_percent,
            obs(Some(0), &q.projection.evidence)
        );
    }
    #[test]
    fn credits_and_spend_are_distinct() {
        let q = parse(r#"{"rateLimits":{"credits":{"hasCredits":true,"unlimited":false,"balance":"1.2500"},"individualLimit":{"unit":"usd","used":"0.020","limit":"unlimited","remainingPercent":100,"resetsAt":70},"spendControlReached":false},"rateLimitResetCredits":{"availableCount":2}}"#).unwrap();
        let b = &q.buckets[0];
        assert_eq!(
            b.credits.as_ref().unwrap().balance.as_deref(),
            Some("1.2500")
        );
        let s = b.spend.as_ref().unwrap();
        assert_eq!(s.unit, Unit::Usd);
        assert_eq!(s.limit, Cap::Unlimited);
        assert_eq!(s.remaining_percent, None);
        assert_eq!(s.used, "0.020");
        assert_eq!(q.available_reset_credits, Some(2));
    }
    #[test]
    fn invalid_and_duplicate_buckets_rejected() {
        for s in [
            r#"{"rateLimits":{},"rateLimitsByLimitId":{"codex":{},"codex":{}}}"#,
            r#"{"rateLimits":{},"rateLimitsByLimitId":{"codex":{"limitId":"other"}}}"#,
            r#"{"rateLimits":{"primary":{"usedPercent":-1}}}"#,
            r#"{"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":0}}}"#,
            r#"{"rateLimits":{"primary":{"usedPercent":1,"resetsAt":9223372036854775807}}}"#,
            r#"{"rateLimits":{},"rateLimitResetCredits":{"availableCount":-1}}"#,
        ] {
            assert!(parse(s).is_err());
        }
    }
    #[test]
    fn decimal_preserves_precision() {
        assert_eq!(decimal("-0.0100".into()).unwrap(), "-0.0100");
        for s in ["", "NaN", "1e2", "1.", ".2", "1.2.3", "+1", " 1"] {
            assert!(decimal(s.into()).is_err());
        }
    }
}
