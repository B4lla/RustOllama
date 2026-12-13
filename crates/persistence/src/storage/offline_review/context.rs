//! Redacted canonical context inspection under the existing offline owner lease.
//! No payload reads, renderer, tokenizer, reservations or execution.
use crate::{
    CompactionAssessment, CompactionMode, ContextChangeKind, ContextMember, Instance, Result,
    StoreError, TokenObservation,
};
use ai_domain::SessionId;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub revision: u64,
    pub mode: CompactionMode,
    pub provider_bound: bool,
    pub cooldown_ms: u64,
    pub min_reduction_percent: u8,
    pub max_attempts: u32,
    pub created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub revision: u64,
    pub parent: Option<u64>,
    pub latest: bool,
    pub sealed_ms: u64,
    pub available_tokens: u64,
    pub total_tokens: TokenObservation,
    pub member_count: usize,
    pub offset: usize,
    pub members: Vec<ContextMember>,
    pub next: Option<usize>,
    pub change: Option<ContextChangeKind>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub session: SessionId,
    pub revision: Option<Revision>,
    pub policy: Option<Policy>,
    pub assessment: Option<CompactionAssessment>,
    pub observed_ms: u64,
}
pub(super) async fn read(
    db: &Instance,
    uid: u32,
    session: SessionId,
    revision: Option<u64>,
    offset: usize,
) -> Result<View> {
    use std::time::{SystemTime, UNIX_EPOCH};
    if revision == Some(0)
        || (offset != 0 && revision.is_none())
        || offset > 512
        || offset % 15 != 0
    {
        return Err(StoreError::InvalidCatalogPage);
    }
    let observed_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StoreError::Integrity)?
            .as_millis(),
    )
    .map_err(|_| StoreError::IntegerRange)?;
    let latest = db.read_context_revision(uid, &session, None).await?;
    let latest_no = latest.as_ref().map(|r| r.revision);
    let selected = match revision {
        Some(n) if latest_no != Some(n) => Some(
            db.read_context_revision(uid, &session, Some(n))
                .await?
                .ok_or(StoreError::SourceChanged)?,
        ),
        _ => latest,
    };
    let policy = db
        .read_compaction_policy(uid, &session)
        .await?
        .map(|p| Policy {
            revision: p.revision,
            mode: p.draft.mode,
            provider_bound: p.draft.account.is_some(),
            cooldown_ms: p.draft.cooldown_ms,
            min_reduction_percent: p.draft.min_reduction_percent,
            max_attempts: p.draft.max_attempts,
            created_ms: p.created_ms,
        });
    let assessment = if let Some(r) = selected.as_ref().filter(|r| Some(r.revision) == latest_no) {
        // The offline reader cannot attest runtime idleness or manual approval.
        Some(
            db.assess_compaction(uid, &session, r.revision, observed_ms, false, false)
                .await?,
        )
    } else {
        None
    };
    let revision = if let Some(r) = selected {
        let member_count = r.members.len();
        if offset > 0 && offset >= member_count {
            return Err(StoreError::InvalidCatalogPage);
        }
        let end = offset.saturating_add(15).min(member_count);
        Some(Revision {
            revision: r.revision,
            parent: r.parent,
            latest: Some(r.revision) == latest_no,
            sealed_ms: r.sealed_ms,
            available_tokens: r.available_tokens,
            total_tokens: r.total_tokens,
            member_count,
            offset,
            members: r.members.into_iter().skip(offset).take(15).collect(),
            next: (end < member_count).then_some(end),
            change: r.change,
        })
    } else {
        None
    };
    Ok(View {
        session,
        revision,
        policy,
        assessment,
        observed_ms,
    })
}
