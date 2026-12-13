//! Durable local compaction preflight and reservation journal.
//! No executor, model call, authenticated clock, or external provider control.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    ContextRenderBinding, Instance, PreferenceScope, ProviderAccountKey, Result, StoreError,
    TokenObservation,
};
use ai_domain::SessionId;
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    Native,
    Manual,
    Absolute(u64),
    Percent(u8),
}
impl CompactionMode {
    fn parts(self) -> Result<(&'static str, Option<i64>)> {
        match self {
            Self::Native => Ok(("native", None)),
            Self::Manual => Ok(("manual", None)),
            Self::Absolute(n) if n > 0 => Ok(("absolute", Some(int(n)?))),
            Self::Percent(n) if (1..=100).contains(&n) => Ok(("percent", Some(i64::from(n)))),
            _ => Err(StoreError::ContextTransition),
        }
    }
    fn parse(mode: &str, value: Option<i64>) -> Result<Self> {
        match (mode, value) {
            ("native", None) => Ok(Self::Native),
            ("manual", None) => Ok(Self::Manual),
            ("absolute", Some(n)) if n > 0 => Ok(Self::Absolute(uint(n)?)),
            ("percent", Some(n)) if (1..=100).contains(&n) => Ok(Self::Percent(
                u8::try_from(n).map_err(|_| StoreError::Integrity)?,
            )),
            _ => Err(StoreError::Integrity),
        }
    }
    /// Percentage of available input, not billed tokens or raw window.
    /// Round upward, using widened arithmetic to avoid overflow.
    pub fn threshold(self, input_limit: u64) -> Result<Option<u64>> {
        if input_limit == 0 {
            return Err(StoreError::ContextTransition);
        }
        self.parts()?;
        match self {
            Self::Native | Self::Manual => Ok(None),
            Self::Absolute(n) if n <= input_limit => Ok(Some(n)),
            Self::Absolute(_) => Err(StoreError::ContextTransition),
            Self::Percent(p) => Ok(Some(
                ((u128::from(input_limit) * u128::from(p) + 99) / 100) as u64,
            )),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPolicyDraft {
    pub binding: ContextRenderBinding,
    pub account: Option<(ProviderAccountKey, u64)>,
    pub mode: CompactionMode,
    pub cooldown_ms: u64,
    pub min_reduction_percent: u8,
    pub max_attempts: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPolicyRecord {
    pub revision: u64,
    pub draft: CompactionPolicyDraft,
    pub created_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionAttemptState {
    Reserved,
    Unknown,
    Failed,
    Succeeded,
}
impl CompactionAttemptState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "reserved" => Ok(Self::Reserved),
            "unknown" => Ok(Self::Unknown),
            "failed" => Ok(Self::Failed),
            "succeeded" => Ok(Self::Succeeded),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionAttemptRecord {
    pub id: String,
    pub policy_revision: u64,
    pub before: u64,
    pub manual: bool,
    pub created_ms: u64,
    pub deadline_ms: u64,
    pub updated_ms: u64,
    pub state: CompactionAttemptState,
    pub evidence_ref: Option<String>,
    pub after: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionReadiness {
    Ready,
    NoPolicy,
    Stale,
    NativeOnly,
    ExternalNotIntegrated,
    UnknownCount,
    ManualOnly,
    BelowThreshold,
    InvalidThreshold,
    Pending,
    AlreadyAttempted,
    Cooldown,
    Exhausted,
    Clock,
    Busy,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionAssessment {
    pub readiness: CompactionReadiness,
    pub policy_revision: Option<u64>,
    pub context_revision: u64,
    pub input_limit: Option<u64>,
    pub count: TokenObservation,
    pub requested_threshold: Option<u64>,
    /// True only for requested native mode, not a confirmed provider capability.
    pub provider_native: bool,
}
type PolicyRow = (
    i64,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    String,
    Option<i64>,
    i64,
    i64,
    i64,
    i64,
);
fn decode_policy(row: PolicyRow) -> Result<CompactionPolicyRecord> {
    let (
        rev,
        model,
        tokenizer,
        template,
        account,
        epoch,
        cap,
        mode,
        value,
        cooldown,
        reduction,
        max,
        created,
    ) = row;
    let account = match (account, epoch, cap) {
        (None, None, None) => None,
        (Some(id), Some(epoch), Some(cap)) if valid_id(&id) && epoch > 0 && cap > 0 => Some((
            ProviderAccountKey {
                id,
                epoch: uint(epoch)?,
            },
            uint(cap)?,
        )),
        _ => return Err(StoreError::Integrity),
    };
    Ok(CompactionPolicyRecord {
        revision: uint(rev)?,
        created_ms: uint(created)?,
        draft: CompactionPolicyDraft {
            binding: ContextRenderBinding {
                model_hash: decode_hash(model)?,
                tokenizer_hash: decode_hash(tokenizer)?,
                template_tools_hash: decode_hash(template)?,
            },
            account,
            mode: CompactionMode::parse(&mode, value)?,
            cooldown_ms: uint(cooldown)?,
            min_reduction_percent: u8::try_from(reduction).map_err(|_| StoreError::Integrity)?,
            max_attempts: u32::try_from(max).map_err(|_| StoreError::Integrity)?,
        },
    })
}
async fn policy_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    s: &SessionId,
) -> Result<Option<CompactionPolicyRecord>> {
    let row:Option<PolicyRow>=sqlx::query_as("SELECT revision_no,model_hash,tokenizer_hash,template_tools_hash,account_id,account_epoch,capability_revision,mode,threshold_value,cooldown_ms,min_reduction_percent,max_attempts,created_ms FROM context_compaction_policy WHERE owner_id=? AND session_id=? ORDER BY revision_no DESC LIMIT 1")
        .bind(owner).bind(s.as_str()).fetch_optional(&mut **tx).await?;
    row.map(decode_policy).transpose()
}
async fn assess_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    s: &SessionId,
    revision: u64,
    now: u64,
    manual: bool,
    idle: bool,
) -> Result<CompactionAssessment> {
    let at = int(now)?;
    let mut out = CompactionAssessment {
        readiness: CompactionReadiness::NoPolicy,
        policy_revision: None,
        context_revision: revision,
        input_limit: None,
        count: TokenObservation::Unknown,
        requested_threshold: None,
        provider_native: false,
    };
    let Some(p) = policy_on(tx, owner, s).await? else {
        return Ok(out);
    };
    out.policy_revision = Some(p.revision);
    let provider:Option<(String,Option<i64>,Option<i64>)>=sqlx::query_as("SELECT provider_kind,capability_observed_ms,capability_expires_ms FROM context_compaction_policy_current WHERE owner_id=? AND session_id=? AND revision_no=?")
        .bind(owner).bind(s.as_str()).bind(int(p.revision)?).fetch_optional(&mut **tx).await?;
    let Some((provider, observed, expires)) = provider else {
        out.readiness = CompactionReadiness::Stale;
        return Ok(out);
    };
    out.provider_native = p.draft.mode == CompactionMode::Native;
    if p.created_ms > now || observed.is_some_and(|n| n > at) {
        out.readiness = CompactionReadiness::Clock;
        return Ok(out);
    }
    if expires.is_some_and(|n| n <= at) {
        out.readiness = CompactionReadiness::Stale;
        return Ok(out);
    }
    let row:Option<(Vec<u8>,Vec<u8>,Vec<u8>,i64,i64,i64,String,Option<i64>,i64)>=sqlx::query_as("SELECT r.model_hash,r.tokenizer_hash,r.template_tools_hash,r.window_tokens,r.output_reserve,r.margin,z.observation,z.total_tokens,z.sealed_ms FROM context_revision r JOIN context_receipt z USING(owner_id,session_id,revision_no) WHERE r.owner_id=? AND r.session_id=? AND r.revision_no=? AND r.revision_no=(SELECT max(q.revision_no) FROM context_revision q WHERE q.owner_id=r.owner_id AND q.session_id=r.session_id)")
        .bind(owner).bind(s.as_str()).bind(int(revision)?).fetch_optional(&mut **tx).await?;
    let Some((model, tokenizer, template, window, reserve, margin, kind, count, sealed)) = row
    else {
        out.readiness = CompactionReadiness::Stale;
        return Ok(out);
    };
    let binding = ContextRenderBinding {
        model_hash: decode_hash(model)?,
        tokenizer_hash: decode_hash(tokenizer)?,
        template_tools_hash: decode_hash(template)?,
    };
    let margin = uint(margin)?;
    let limit = uint(window)?
        .checked_sub(uint(reserve)?)
        .and_then(|n| n.checked_sub(margin))
        .filter(|n| *n > 0)
        .ok_or(StoreError::Integrity)?;
    out.input_limit = Some(limit);
    out.count = TokenObservation::parse(&kind, count)?;
    if binding != p.draft.binding {
        out.readiness = CompactionReadiness::Stale;
        return Ok(out);
    }
    if sealed > at {
        out.readiness = CompactionReadiness::Clock;
        return Ok(out);
    }
    match p.draft.mode.threshold(limit) {
        Ok(n) => out.requested_threshold = n,
        Err(_) => {
            out.readiness = CompactionReadiness::InvalidThreshold;
            return Ok(out);
        }
    }
    if p.draft.mode == CompactionMode::Native {
        out.readiness = CompactionReadiness::NativeOnly;
        return Ok(out);
    }
    if provider != "local" {
        out.readiness = CompactionReadiness::ExternalNotIntegrated;
        return Ok(out);
    }
    if !idle {
        out.readiness = CompactionReadiness::Busy;
        return Ok(out);
    }
    let (open,used,last,attempts):(i64,i64,Option<i64>,i64)=sqlx::query_as("SELECT coalesce(max(state IN ('reserved','unknown')),0),coalesce(max(before_no=?),0),max(updated_ms),coalesce(sum(policy_revision=?),0) FROM context_compaction_attempt WHERE owner_id=? AND session_id=?")
        .bind(int(revision)?).bind(int(p.revision)?).bind(owner).bind(s.as_str()).fetch_one(&mut **tx).await?;
    if last.is_some_and(|n| n > at) {
        out.readiness = CompactionReadiness::Clock;
        return Ok(out);
    }
    if open != 0 {
        out.readiness = CompactionReadiness::Pending;
        return Ok(out);
    }
    if used != 0 {
        out.readiness = CompactionReadiness::AlreadyAttempted;
        return Ok(out);
    }
    if attempts >= i64::from(p.draft.max_attempts) {
        out.readiness = CompactionReadiness::Exhausted;
        return Ok(out);
    }
    if let Some(last) = last {
        if uint(at - last)? < p.draft.cooldown_ms {
            out.readiness = CompactionReadiness::Cooldown;
            return Ok(out);
        }
    }
    let invalid:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? AND i.category='attachment' AND NOT EXISTS(SELECT 1 FROM context_attachment_current a WHERE a.owner_id=i.owner_id AND a.session_id=i.session_id AND a.item_id=i.item_id))")
        .bind(owner).bind(s.as_str()).bind(int(revision)?).fetch_one(&mut **tx).await?;
    if invalid != 0 {
        out.readiness = CompactionReadiness::Stale;
        return Ok(out);
    }
    // Delegated results must retain their exact accepted, current lineage too.
    if let Err(e) =
        crate::delegation_context::check_delegated_context_on(tx, owner, s, revision).await
    {
        if matches!(&e, StoreError::ContextTransition) {
            out.readiness = CompactionReadiness::Stale;
            return Ok(out);
        }
        return Err(e);
    }
    let TokenObservation::Measured(count) = out.count else {
        out.readiness = CompactionReadiness::UnknownCount;
        return Ok(out);
    };
    if count == 0 {
        out.readiness = CompactionReadiness::UnknownCount;
        return Ok(out);
    }
    out.readiness = if manual {
        CompactionReadiness::Ready
    } else {
        match out.requested_threshold {
            None => CompactionReadiness::ManualOnly,
            Some(n) if count < n => CompactionReadiness::BelowThreshold,
            Some(_) => CompactionReadiness::Ready,
        }
    };
    Ok(out)
}

impl Instance {
    /// Explicit per-session override; no inferred defaults or project-wide inheritance.
    pub async fn record_compaction_policy(
        &mut self,
        uid: u32,
        s: &SessionId,
        expected: u64,
        d: &CompactionPolicyDraft,
        now: u64,
    ) -> Result<u64> {
        let (mode, value) = d.mode.parts()?;
        if ![
            d.binding.model_hash,
            d.binding.tokenizer_hash,
            d.binding.template_tools_hash,
        ]
        .iter()
        .all(valid_hash)
            || d.cooldown_ms == 0
            || !(1..=100).contains(&d.min_reduction_percent)
            || !(1..=128).contains(&d.max_attempts)
        {
            return Err(StoreError::ContextTransition);
        }
        let (account, epoch, cap) = match &d.account {
            None => (None, None, None),
            Some((k, c)) if valid_id(&k.id) && k.epoch > 0 && *c > 0 => {
                (Some(k.id.as_str()), Some(int(k.epoch)?), Some(int(*c)?))
            }
            _ => return Err(StoreError::ContextTransition),
        };
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let current = policy_on(&mut tx, &owner, s)
            .await?
            .map_or(0, |p| p.revision);
        if current != expected {
            return Err(StoreError::ContextTransition);
        }
        let next = expected.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO context_compaction_policy(owner_id,session_id,revision_no,model_hash,tokenizer_hash,template_tools_hash,account_id,account_epoch,capability_revision,mode,threshold_value,cooldown_ms,min_reduction_percent,max_attempts,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(s.as_str()).bind(int(next)?).bind(d.binding.model_hash.as_slice()).bind(d.binding.tokenizer_hash.as_slice()).bind(d.binding.template_tools_hash.as_slice())
            .bind(account).bind(epoch).bind(cap).bind(mode).bind(value).bind(int(d.cooldown_ms)?).bind(i64::from(d.min_reduction_percent)).bind(i64::from(d.max_attempts)).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(next)
    }
    pub async fn read_compaction_policy(
        &self,
        uid: u32,
        s: &SessionId,
    ) -> Result<Option<CompactionPolicyRecord>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let result = policy_on(&mut tx, &owner, s).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn assess_compaction(
        &self,
        uid: u32,
        s: &SessionId,
        revision: u64,
        now: u64,
        manual: bool,
        idle: bool,
    ) -> Result<CompactionAssessment> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let result = assess_on(&mut tx, &owner, s, revision, now, manual, idle).await?;
        tx.commit().await?;
        Ok(result)
    }
    /// Reservation only. Caller-provided idle/time are declarations, not a lease.
    pub async fn reserve_compaction(
        &mut self,
        uid: u32,
        s: &SessionId,
        revision: u64,
        policy_revision: u64,
        attempt: &str,
        now: u64,
        deadline: u64,
        manual: bool,
        idle: bool,
    ) -> Result<CompactionAssessment> {
        if !valid_id(attempt) || deadline <= now || revision == 0 || policy_revision == 0 {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let mut result = assess_on(&mut tx, &owner, s, revision, now, manual, idle).await?;
        if result.policy_revision != Some(policy_revision) {
            result.readiness = CompactionReadiness::Stale;
        }
        if result.readiness == CompactionReadiness::Ready {
            sqlx::query("INSERT INTO context_compaction_attempt(owner_id,session_id,attempt_id,policy_revision,before_no,manual,created_ms,deadline_ms,updated_ms) VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(s.as_str()).bind(attempt).bind(int(policy_revision)?).bind(int(revision)?).bind(if manual{1_i64}else{0_i64}).bind(int(now)?).bind(int(deadline)?).bind(int(now)?).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(result)
    }
    /// Quarantine an expired reservation. Unknown retains its slot and is never retried.
    pub async fn recover_compaction(&mut self, uid: u32, s: &SessionId, now: u64) -> Result<bool> {
        let at = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let reversed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_compaction_attempt WHERE owner_id=? AND session_id=? AND updated_ms>?)")
            .bind(&owner).bind(s.as_str()).bind(at).fetch_one(&mut *tx).await?;
        if reversed != 0 {
            return Err(StoreError::ContextTransition);
        }
        let n=sqlx::query("UPDATE context_compaction_attempt SET state='unknown',updated_ms=? WHERE owner_id=? AND session_id=? AND state='reserved' AND deadline_ms<=?")
            .bind(at).bind(&owner).bind(s.as_str()).bind(at).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok(n == 1)
    }
    /// Explicit reconciliation. Failure is a host declaration with evidence;
    /// success requires the exact persisted compaction and measured reduction.
    pub async fn resolve_compaction(
        &mut self,
        uid: u32,
        s: &SessionId,
        attempt: &str,
        after: Option<u64>,
        evidence: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_id(attempt) || !valid_id(evidence) || after == Some(0) {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let n=sqlx::query("UPDATE context_compaction_attempt SET state=?,updated_ms=?,evidence_ref=?,after_no=? WHERE owner_id=? AND session_id=? AND attempt_id=? AND state IN ('reserved','unknown')")
            .bind(if after.is_some(){"succeeded"}else{"failed"}).bind(int(now)?).bind(evidence).bind(after.map(int).transpose()?).bind(&owner).bind(s.as_str()).bind(attempt).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ContextTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn read_compaction_attempt(
        &self,
        uid: u32,
        s: &SessionId,
        attempt: &str,
    ) -> Result<Option<CompactionAttemptRecord>> {
        if !valid_id(attempt) {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(s.clone())).await?;
        let row:Option<(i64,i64,i64,i64,i64,String,i64,Option<String>,Option<i64>)>=sqlx::query_as("SELECT policy_revision,before_no,manual,created_ms,deadline_ms,state,updated_ms,evidence_ref,after_no FROM context_compaction_attempt WHERE owner_id=? AND session_id=? AND attempt_id=?")
            .bind(&owner).bind(s.as_str()).bind(attempt).fetch_optional(&mut *tx).await?;
        let result = row
            .map(
                |(policy, before, manual, created, deadline, state, updated, evidence, after)| {
                    Ok::<_, StoreError>(CompactionAttemptRecord {
                        id: attempt.into(),
                        policy_revision: uint(policy)?,
                        before: uint(before)?,
                        manual: manual == 1,
                        created_ms: uint(created)?,
                        deadline_ms: uint(deadline)?,
                        updated_ms: uint(updated)?,
                        state: CompactionAttemptState::parse(&state)?,
                        evidence_ref: evidence,
                        after: after.map(uint).transpose()?,
                    })
                },
            )
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
}
