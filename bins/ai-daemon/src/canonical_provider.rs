//! Trusted in-process bridge from a version-pinned provider gateway binding
//! to the canonical F01 session. No authentication, secret read, launch,
//! network call or automatic account migration is performed here.
use ai_domain::{Observation, RunId, SessionId, Support};
use ai_persistence::{
    BillingKind, CapabilityDraft, Instance, ProviderAccountKey, ProviderKind, ProviderSessionState,
    StoreError, TokenObservation, UsageDraft, UsageMetric,
};
use ai_provider_gateway::{
    AccountSnapshot, AccountState, Billing, Negotiated, ThreadBinding, UsageReport,
};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum Error {
    Store(StoreError),
    Gateway(ai_provider_gateway::Error),
    Mismatch,
    UnsupportedObservation,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("canonical provider host rejected the reviewed binding")
    }
}
impl std::error::Error for Error {}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<ai_provider_gateway::Error> for Error {
    fn from(e: ai_provider_gateway::Error) -> Self {
        Self::Gateway(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
fn field(h: &mut Sha256, b: &str) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b.as_bytes());
}
fn support(v: Support) -> u8 {
    match v {
        Support::Unknown => 0,
        Support::Unsupported => 1,
        Support::Supported => 2,
    }
}
/// Versioned, unambiguous digest of the negotiation, including every capability,
/// account/model/revision, expiry and ordered effort selection list.
pub fn negotiation_digest(n: &Negotiated) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/provider-negotiation/v1");
    for v in [
        n.account.owner.as_str(),
        n.account.provider.as_str(),
        n.account.account.as_str(),
        n.model.as_str(),
        n.revision.as_str(),
    ] {
        field(&mut h, v);
    }
    // Gateway admission accepts only V1; this digest is not a generic wire format.
    h.update(n.valid_until_ms.to_be_bytes());
    let c = &n.capabilities;
    for v in [
        &c.chat,
        &c.agent,
        &c.image,
        &c.reasoning_levels,
        &c.tool_toggles,
        &c.native_subagents,
        &c.context,
        &c.compaction,
        &c.resume,
        &c.fork,
        &c.token_usage,
        &c.rate_windows,
        &c.reset_time,
        &c.cost,
        &c.permissions,
        &c.cancellation,
    ] {
        h.update([support(v.clone())]);
    }
    h.update((n.efforts.len() as u64).to_be_bytes());
    for e in &n.efforts {
        field(&mut h, e.as_str());
    }
    h.finalize().into()
}
/// Explicit host-reviewed account epoch; never derived from provider response
/// identifiers or automatically selected from the latest epoch.
pub struct Review<'a> {
    pub session: &'a SessionId,
    pub account: &'a ProviderAccountKey,
    pub thread: &'a ThreadBinding,
    pub profile: &'a AccountSnapshot,
    pub negotiated: &'a Negotiated,
}
async fn checked(db: &Instance, uid: u32, r: &Review<'_>, now: u64) -> Result<()> {
    let binding = r.thread.binding();
    binding.revalidate(r.profile, r.negotiated, now)?;
    let selection = binding.selection();
    let scope = db
        .browser_session_scope(uid, r.session)
        .await?
        .ok_or(Error::Mismatch)?;
    if selection.scope.owner != scope.owner
        || selection.scope.workspace != scope.workspace
        || selection.scope.project.as_ref() != Some(&scope.project)
        || selection.scope.conversation != scope.conversation
        || selection.account.account.as_str() != r.account.id.as_str()
        || selection.account.owner != scope.owner
        || r.profile.state != AccountState::Active
        || binding.billing() != Billing::Subscription
    {
        return Err(Error::Mismatch);
    }
    let provider = match selection.account.provider.as_str() {
        "codex" => ProviderKind::Codex,
        "claude" => ProviderKind::Claude,
        _ => return Err(Error::Mismatch),
    };
    let account = db
        .provider_account(uid, r.account)
        .await?
        .ok_or(Error::Mismatch)?;
    if account.provider != provider
        || account.billing != BillingKind::Subscription
        || account.revoked_ms.is_some()
        || account.bound_ms > now
        || !db.is_latest_provider_epoch(uid, r.account).await?
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
/// Record a fresh negotiation only after the trusted host has independently
/// authenticated the account/profile. Does not update an existing session.
pub async fn record_capability(
    db: &mut Instance,
    uid: u32,
    r: &Review<'_>,
    expected: u64,
    adapter: &str,
    now: u64,
) -> Result<u64> {
    checked(db, uid, r, now).await?;
    let draft = CapabilityDraft {
        adapter_version: adapter.into(),
        hash: negotiation_digest(r.negotiated),
        expires_ms: Some(r.profile.valid_until_ms.min(r.negotiated.valid_until_ms)),
    };
    Ok(db
        .append_provider_capability(uid, r.account, expected, &draft, now)
        .await?)
}
pub(super) async fn current(
    db: &Instance,
    uid: u32,
    r: &Review<'_>,
    revision: u64,
    now: u64,
) -> Result<()> {
    checked(db, uid, r, now).await?;
    let c = db
        .current_provider_capability(uid, r.account, now)
        .await?
        .ok_or(Error::Mismatch)?;
    if c.revision != revision
        || c.hash != negotiation_digest(r.negotiated)
        || c.expires_ms != Some(r.profile.valid_until_ms.min(r.negotiated.valid_until_ms))
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}
/// Persist an exact logical thread. The opaque thread ID is not a login token.
pub async fn save_session(
    db: &mut Instance,
    uid: u32,
    r: &Review<'_>,
    revision: u64,
    now: u64,
) -> Result<()> {
    current(db, uid, r, revision, now).await?;
    Ok(db
        .bind_provider_session(
            uid,
            r.session,
            r.account,
            revision,
            r.thread.id().as_str(),
            now,
        )
        .await?)
}
/// Recheck the saved session and the run's actual catalog linkage before
/// recording the turn. This receipt never grants external dispatch.
pub async fn record_turn(
    db: &mut Instance,
    uid: u32,
    r: &Review<'_>,
    revision: u64,
    run: &RunId,
    turn: &str,
    now: u64,
) -> Result<()> {
    current(db, uid, r, revision, now).await?;
    let saved = db
        .inspect_provider_session(uid, r.session, now)
        .await?
        .ok_or(Error::Mismatch)?;
    if saved.state != ProviderSessionState::Saved
        || saved.binding.account != *r.account
        || saved.binding.capability_revision != revision
        || saved.binding.thread_ref != r.thread.id().as_str()
    {
        return Err(Error::Mismatch);
    }
    let linked = db.run_session(uid, run).await?.ok_or(Error::Mismatch)?;
    let selection = r.thread.binding().selection();
    if linked.session != *r.session
        || linked.conversation != selection.scope.conversation
        || linked.project.as_ref().is_none_or(|p| {
            p.workspace != selection.scope.workspace
                || Some(&p.project) != selection.scope.project.as_ref()
        })
    {
        return Err(Error::Mismatch);
    }
    Ok(db
        .bind_provider_turn(uid, r.session, run, r.account, revision, turn, now)
        .await?)
}
fn observation(v: &Observation<u64>) -> Result<TokenObservation> {
    match v {
        Observation::Unknown => Ok(TokenObservation::Unknown),
        Observation::Estimated { value, .. } => Ok(TokenObservation::Estimated(*value)),
        Observation::Measured { value, .. } => Ok(TokenObservation::Measured(*value)),
        // V22 cannot preserve these provenance distinctions. Fail rather than
        // relabel reported usage or not-applicable as measured or zero.
        Observation::Reported { .. } | Observation::NotApplicable => {
            Err(Error::UnsupportedObservation)
        }
    }
}
/// Import one already-correlated run observation, not thread totals or quota.
/// Trusted caller supplies the gateway run after accepting the provider event.
/// Preserve exact evidence; do not infer billed totals or cost.
pub async fn record_run_usage(
    db: &mut Instance,
    uid: u32,
    r: &Review<'_>,
    revision: u64,
    run: &RunId,
    expected: u64,
    report: &UsageReport,
    now: u64,
) -> Result<u64> {
    current(db, uid, r, revision, now).await?;
    if report.billing != Billing::Subscription
        || r.thread.binding().capabilities().token_usage != Support::Supported
    {
        return Err(Error::Mismatch);
    }
    let saved = db
        .inspect_provider_session(uid, r.session, now)
        .await?
        .ok_or(Error::Mismatch)?;
    if saved.state != ProviderSessionState::Saved
        || saved.binding.account != *r.account
        || saved.binding.capability_revision != revision
        || saved.binding.thread_ref != r.thread.id().as_str()
    {
        return Err(Error::Mismatch);
    }
    let drafts = [
        UsageDraft {
            metric: UsageMetric::Input,
            observation: observation(&report.tokens.input)?,
            evidence_ref: report.evidence.as_str().into(),
        },
        UsageDraft {
            metric: UsageMetric::Output,
            observation: observation(&report.tokens.output)?,
            evidence_ref: report.evidence.as_str().into(),
        },
    ];
    Ok(db
        .append_provider_usage_batch(uid, r.session, run, expected, &drafts, now)
        .await?)
}
#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::EvidenceId;
    #[test]
    fn v22_never_coerces_provider_reported_or_not_applicable() {
        let evidence = EvidenceId::parse("evidence").expect("valid fixture");
        assert!(matches!(
            observation(&Observation::Reported {
                value: 12,
                evidence: evidence.clone()
            }),
            Err(Error::UnsupportedObservation)
        ));
        assert!(matches!(
            observation(&Observation::NotApplicable),
            Err(Error::UnsupportedObservation)
        ));
        assert_eq!(
            observation(&Observation::Unknown).expect("unknown"),
            TokenObservation::Unknown
        );
        assert_eq!(
            observation(&Observation::Measured { value: 0, evidence }).expect("zero"),
            TokenObservation::Measured(0)
        );
    }
}
