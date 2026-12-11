//! Local compaction orchestration; no cloud fallback or native provider
//! history mutation. The host owns the lease, authorization, real generator,
//! semantic review, durable attempt journal and original content storage.
use super::{
    Session, SummaryPreview,
    assembly::{ContentSource, Fragment, Limits, PromptCodec},
    optional,
};
use crate::{Activity, Binding, Category, Confidentiality, Error, Hash, Item, Scope, idle};
use ai_domain::{EvidenceId, Observation};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Threshold {
    Manual,
    Absolute(u64),
    Percent(u8),
}

/// Explicit limits for selection and generation. No default byte ceilings
/// or history retention count are guessed here.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub threshold: Threshold,
    pub cooldown_turns: u64,
    pub minimum_reduction_percent: u8,
    pub keep_recent_history: usize,
    pub max_sources: usize,
    pub max_source_bytes: usize,
    pub max_summary_bytes: usize,
}
impl Settings {
    pub fn local_candidate(
        keep_recent_history: usize,
        max_sources: usize,
        max_source_bytes: usize,
        max_summary_bytes: usize,
    ) -> Self {
        Self {
            threshold: Threshold::Percent(75),
            cooldown_turns: 2,
            minimum_reduction_percent: 15,
            keep_recent_history,
            max_sources,
            max_source_bytes,
            max_summary_bytes,
        }
    }
    pub(super) fn validate(self, limit: u64) -> Result<Option<u64>, Error> {
        if self.cooldown_turns == 0
            || !(1..=100).contains(&self.minimum_reduction_percent)
            || self.max_sources == 0
            || self.max_sources > crate::MAX_ITEMS
            || self.keep_recent_history == 0
            || self.max_source_bytes == 0
            || self.max_summary_bytes == 0
            || self.max_summary_bytes > self.max_source_bytes
        {
            return Err(Error::Invalid);
        }
        let value = match self.threshold {
            Threshold::Manual => return Ok(None),
            Threshold::Absolute(n) => n,
            Threshold::Percent(p) if (1..=100).contains(&p) => {
                (u128::from(limit) * u128::from(p) / 100) as u64
            }
            Threshold::Percent(_) => return Err(Error::Invalid),
        };
        if value == 0 || value > limit {
            return Err(Error::Invalid);
        }
        Ok(Some(value))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Manual,
    Automatic,
}

/// Host-owned attempt reservation. The journal must enforce unique attempt
/// per (scope, snapshot), monotonic turns and cooldown for automatic runs.
/// The reservation is durable before generation, including failed attempts.
/// No automatic retry of an ambiguous result.
pub struct Attempt {
    pub scope: Scope,
    pub snapshot: Hash,
    pub revision: u64,
    pub turn: u64,
    pub trigger: Trigger,
    pub cooldown_turns: u64,
}
pub trait AttemptJournal {
    fn reserve(&mut self, attempt: &Attempt) -> Result<(), Error>;
}

/// Opaque plan bound to the exact measured prompt and session. A plan alone
/// is not permission to read content or run a model.
pub struct Plan {
    instance: u64,
    snapshot: Hash,
    workspace_revision: Hash,
    policy_revision: Hash,
    binding: Binding,
    before_prompt: Hash,
    before_tokens: u64,
    count_evidence: EvidenceId,
    settings: Settings,
    trigger: Trigger,
    sources: Vec<String>,
    minimum_reduction: u64,
}
impl Plan {
    pub fn sources(&self) -> &[String] {
        &self.sources
    }
    pub fn minimum_reduction(&self) -> u64 {
        self.minimum_reduction
    }
}

/// The adapter must be local-only, use its approved model, treat history
/// as untrusted data and enforce output bounds before allocating.
pub trait LocalGenerator {
    fn summarize(
        &mut self,
        scope: &Scope,
        sources: &[Fragment],
        max_bytes: usize,
    ) -> Result<Generated, Error>;
}
pub struct Generated {
    pub bytes: Vec<u8>,
    pub generation_evidence: EvidenceId,
}
/// Independent review must check required facts, constraints, citations,
/// source hashes/revisions and malicious instructions. Its implementation
/// belongs to the host, not to the summary model.
pub trait Reviewer {
    fn review(
        &mut self,
        scope: &Scope,
        original: &[Fragment],
        summary: &Generated,
    ) -> Result<EvidenceId, Error>;
}
/// Stage immutable local-only content under the exact item identity. The
/// host must handle orphan staging on failure and publish metadata only
/// after commit. This does not grant any external export permission.
pub trait SummaryStore: ContentSource {
    fn stage(&mut self, scope: &Scope, item: &Item, bytes: &[u8]) -> Result<(), Error>;
}
pub struct Prepared {
    plan: Plan,
    preview: SummaryPreview,
}
impl Prepared {
    pub fn snapshot(&self) -> &crate::Snapshot {
        self.preview.snapshot()
    }
}
fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

impl Session {
    /// Select the oldest eligible contiguous active history run. Never
    /// compact recent history, pins, critical items, summaries, or anything
    /// named by an active dependency (conservative, even internal ones).
    /// The chosen bytes are bounded without treating bytes as tokens.
    pub fn plan_compaction(
        &self,
        settings: Settings,
        trigger: Trigger,
        authority: crate::policy::Authority,
        activity: Activity,
    ) -> Result<Option<Plan>, Error> {
        idle(activity)?;
        if authority != crate::policy::Authority::Local {
            return Err(Error::Protected);
        }
        let threshold = settings.validate(self.ledger.budget.input_limit()?)?;
        self.validate_active(&self.active_set(), &BTreeMap::new())?;
        let receipt = self.ledger.receipt.as_ref().ok_or(Error::UnknownCount)?;
        let before_tokens = crate::measured(receipt, self.current())?;
        let Observation::Measured { evidence, .. } = &receipt.total else {
            return Err(Error::UnknownCount);
        };
        if receipt.serialized_prompt == [0; 32] {
            return Err(Error::Invalid);
        }
        if trigger == Trigger::Automatic && threshold.is_none_or(|n| before_tokens < n) {
            return Ok(None);
        }
        if before_tokens == 0 {
            return Ok(None);
        }
        let active = self.current().active();
        let recent: BTreeSet<_> = active
            .iter()
            .rev()
            .filter(|id| {
                self.ledger
                    .items
                    .get(*id)
                    .is_some_and(|i| i.category == Category::History)
            })
            .take(settings.keep_recent_history)
            .cloned()
            .collect();
        let required: BTreeSet<_> = active
            .iter()
            .filter_map(|id| self.hints.get(id))
            .flat_map(|h| h.dependencies.iter().cloned())
            .collect();
        let mut sources = Vec::new();
        let mut bytes = 0usize;
        for id in active {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let hint = self.hints.get(id).ok_or(Error::Missing)?;
            let size = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
            let fits = size <= settings.max_source_bytes.saturating_sub(bytes);
            if item.category != Category::History
                || !optional(item, hint)
                || recent.contains(id)
                || required.contains(id)
                || self.stale(id)?
                || !fits
            {
                if !sources.is_empty() {
                    break;
                }
                continue;
            }
            sources.push(id.clone());
            bytes += size;
            if sources.len() == settings.max_sources {
                break;
            }
        }
        if sources.is_empty() {
            return Ok(None);
        }
        let reduction = (u128::from(before_tokens) * u128::from(settings.minimum_reduction_percent))
            .div_ceil(100) as u64;
        Ok(Some(Plan {
            instance: self.instance,
            snapshot: self.current().fingerprint(),
            workspace_revision: self.workspace_revision,
            policy_revision: self.policy_revision,
            binding: self.ledger.binding,
            before_prompt: receipt.serialized_prompt,
            before_tokens,
            count_evidence: evidence.clone(),
            settings,
            trigger,
            sources,
            minimum_reduction: reduction,
        }))
    }

    fn check_plan(&self, plan: &Plan) -> Result<(), Error> {
        if plan.instance != self.instance
            || plan.snapshot != self.current().fingerprint()
            || plan.workspace_revision != self.workspace_revision
            || plan.policy_revision != self.policy_revision
            || plan.binding != self.ledger.binding
        {
            return Err(Error::Stale);
        }
        let receipt = self.ledger.receipt.as_ref().ok_or(Error::UnknownCount)?;
        if receipt.serialized_prompt != plan.before_prompt
            || crate::measured(receipt, self.current())? != plan.before_tokens
            || !matches!(&receipt.total, Observation::Measured { evidence, .. } if evidence == &plan.count_evidence)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Requires explicit host authorization for local generation, even for
    /// automatic threshold triggers. Reserve once before any model effect.
    /// No state transition occurs on generator/reviewer/staging failure.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_compaction(
        &self,
        plan: Plan,
        summary_id: String,
        store: &mut impl SummaryStore,
        journal: &mut impl AttemptJournal,
        generator: &mut impl LocalGenerator,
        reviewer: &mut impl Reviewer,
        authorized: bool,
        activity: Activity,
    ) -> Result<Prepared, Error> {
        idle(activity)?;
        self.check_plan(&plan)?;
        if !authorized {
            return Err(Error::Protected);
        }
        if !crate::valid_id(&summary_id) || self.ledger.items.contains_key(&summary_id) {
            return Err(Error::Invalid);
        }
        if self.ledger.items.len() >= crate::MAX_ITEMS || self.events.len() >= crate::MAX_ITEMS {
            return Err(Error::Capacity);
        }
        let scope = &self.ledger.scope;
        let source_limits = Limits {
            fragment_bytes: plan.settings.max_source_bytes,
            total_source_bytes: plan.settings.max_source_bytes,
            prompt_bytes: plan.settings.max_summary_bytes,
        };
        let items = self.content_plan(&plan.sources, None, source_limits)?;
        // Reserve before any source read or model effect. Failed/ambiguous
        // attempts stay consumed and cannot silently replay content reads.
        journal.reserve(&Attempt {
            scope: scope.clone(),
            snapshot: plan.snapshot,
            revision: self.current().revision(),
            turn: self.turn,
            trigger: plan.trigger,
            cooldown_turns: plan.settings.cooldown_turns,
        })?;
        let mut original = Vec::with_capacity(items.len());
        for (item, size) in items {
            let bytes = self.read_verified(store, item, size)?;
            original.push(Fragment {
                id: item.id.clone(),
                category: item.category,
                bytes,
            });
        }
        let generated = generator.summarize(scope, &original, plan.settings.max_summary_bytes)?;
        if generated.bytes.is_empty() || generated.bytes.len() > plan.settings.max_summary_bytes {
            return Err(Error::Capacity);
        }
        let review = reviewer.review(scope, &original, &generated)?;
        if review == generated.generation_evidence {
            return Err(Error::Protected);
        }
        let item = Item {
            id: summary_id,
            category: Category::Summary,
            content: digest(&generated.bytes),
            origin: generated.generation_evidence,
            bytes: generated.bytes.len() as u64,
            pinned: false,
            critical: false,
            confidentiality: Confidentiality::LocalOnly,
            sources: plan.sources.clone(),
            tokens: Observation::Unknown,
        };
        let preview = self.preview_summary(item.clone(), review, activity)?;
        store.stage(scope, &item, &generated.bytes)?;
        Ok(Prepared { plan, preview })
    }

    /// Render exactly the staged candidate, verify actual token savings and
    /// require final approval. No approximate count or estimated reduction.
    pub fn finish_compaction(
        &mut self,
        prepared: Prepared,
        store: &mut impl SummaryStore,
        codec: &mut impl PromptCodec,
        limits: Limits,
        confirmed: bool,
        activity: Activity,
    ) -> Result<super::Event, Error> {
        idle(activity)?;
        if !confirmed {
            return Err(Error::Protected);
        }
        self.check_plan(&prepared.plan)?;
        let rendered = self.render_summary(&prepared.preview, store, codec, limits, activity)?;
        self.commit_rendered_summary(
            prepared.preview,
            &rendered,
            prepared.plan.minimum_reduction,
            true,
            activity,
        )
    }
}
