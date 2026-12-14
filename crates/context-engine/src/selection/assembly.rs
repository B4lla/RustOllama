//! Local prompt materialization. The trusted host supplies scope-checked
//! content, a version-bound model codec and a live authorization review.
//! No provider dispatch, filesystem access or raw prompt logging.
use super::{Assembly, AssemblyReview, Preview, Session, SummaryPreview};
use crate::{
    Activity, Binding, Budget, Category, Error, Hash, Item, Receipt, Scope, Snapshot, idle,
};
use ai_domain::{EvidenceId, Observation};
use sha2::{Digest, Sha256};

/// Explicit host memory ceilings (not model token limits).
#[derive(Clone, Copy)]
pub struct Limits {
    pub fragment_bytes: usize,
    pub total_source_bytes: usize,
    pub prompt_bytes: usize,
}
impl Limits {
    pub(super) fn validate(self) -> Result<(), Error> {
        if self.fragment_bytes == 0
            || self.total_source_bytes < self.fragment_bytes
            || self.prompt_bytes == 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// A host adapter must authorize each read within the supplied scope and
/// enforce the byte ceiling before allocating or retrieving the content.
pub trait ContentSource {
    fn read(&mut self, scope: &Scope, item: &Item, max_bytes: usize) -> Result<Vec<u8>, Error>;
}
/// No Debug: contents may include private conversation data.
pub struct Fragment {
    pub id: String,
    pub category: Category,
    pub bytes: Vec<u8>,
}
/// The real model adapter owns template/tool rendering and tokenization.
/// Binding must identify exact versions; counts must include all template
/// overhead. An estimate is not a successful implementation of count().
pub trait PromptCodec {
    fn binding(&self) -> Binding;
    fn render(&mut self, fragments: &[Fragment], max_bytes: usize) -> Result<Vec<u8>, Error>;
    fn count(&mut self, serialized_prompt: &[u8]) -> Result<(u64, EvidenceId), Error>;
}

/// Opaque materialization, bound to one session and exact snapshot. Its
/// bytes are not exposed until the live local admission review succeeds.
pub struct Rendered {
    instance: u64,
    binding: Binding,
    receipt: Receipt,
    bytes: Vec<u8>,
}
impl Rendered {
    pub fn receipt(&self) -> &Receipt {
        &self.receipt
    }
}

/// Admitted local prompt. The host still owns the lease through dispatch.
pub struct LocalPrompt {
    admission: Assembly,
    #[cfg(feature = "llama-http")]
    review: AssemblyReview,
    bytes: Vec<u8>,
}
impl LocalPrompt {
    pub fn admission(&self) -> &Assembly {
        &self.admission
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
    #[cfg(feature = "llama-http")]
    pub(super) fn into_dispatch(self) -> (Assembly, AssemblyReview, Vec<u8>) {
        (self.admission, self.review, self.bytes)
    }
}

fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

impl Session {
    /// Resolve every reference and enforce aggregate limits before I/O.
    pub(super) fn content_plan<'a>(
        &'a self,
        ids: &[String],
        extra: Option<&'a Item>,
        limits: Limits,
    ) -> Result<Vec<(&'a Item, usize)>, Error> {
        limits.validate()?;
        if ids.len() > crate::MAX_ITEMS {
            return Err(Error::Capacity);
        }
        let mut total = 0usize;
        let mut plan = Vec::with_capacity(ids.len());
        for id in ids {
            let item = extra
                .filter(|i| &i.id == id)
                .or_else(|| self.ledger.items.get(id))
                .ok_or(Error::Missing)?;
            let len = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
            total = total.checked_add(len).ok_or(Error::Overflow)?;
            if len == 0 || len > limits.fragment_bytes || total > limits.total_source_bytes {
                return Err(Error::Capacity);
            }
            plan.push((item, len));
        }
        Ok(plan)
    }

    pub(super) fn read_verified(
        &self,
        source: &mut impl ContentSource,
        item: &Item,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let bytes = source.read(&self.ledger.scope, item, len)?;
        if bytes.len() != len || digest(&bytes) != item.content {
            return Err(Error::Stale);
        }
        Ok(bytes)
    }
    /// Initial publication needs all references to exist and authenticate.
    /// No bytes are retained; authorization of subsequent reads is separate.
    pub(super) fn verify_initial_content(
        &self,
        source: &mut impl ContentSource,
        limits: Limits,
    ) -> Result<(), Error> {
        for (item, len) in self.content_plan(&self.order, None, limits)? {
            self.read_verified(source, item, len)?;
        }
        Ok(())
    }

    fn materialize(
        &self,
        snapshot: &Snapshot,
        extra: Option<&Item>,
        source: &mut impl ContentSource,
        codec: &mut impl PromptCodec,
        limits: Limits,
    ) -> Result<Rendered, Error> {
        limits.validate()?;
        let binding = self.ledger.binding;
        if codec.binding() != binding {
            return Err(Error::Stale);
        }
        // Preflight the complete candidate before opening any content.
        let items = self.content_plan(snapshot.active(), extra, limits)?;
        let mut fragments = Vec::with_capacity(items.len());
        for (item, len) in items {
            let bytes = self.read_verified(source, item, len)?;
            fragments.push(Fragment {
                id: item.id.clone(),
                category: item.category,
                bytes,
            });
        }
        let bytes = codec.render(&fragments, limits.prompt_bytes)?;
        if bytes.is_empty() || bytes.len() > limits.prompt_bytes {
            return Err(Error::Capacity);
        }
        let (value, evidence) = codec.count(&bytes)?;
        if codec.binding() != binding {
            return Err(Error::Stale);
        }
        Ok(Rendered {
            instance: self.instance,
            binding,
            receipt: Receipt {
                snapshot: snapshot.fingerprint(),
                serialized_prompt: digest(&bytes),
                total: Observation::Measured { value, evidence },
            },
            bytes,
        })
    }

    /// May count an over-budget current prompt so the host can diagnose it.
    /// Stale or unauthorized content must never be rendered.
    pub fn render_current(
        &self,
        source: &mut impl ContentSource,
        codec: &mut impl PromptCodec,
        limits: Limits,
        activity: Activity,
    ) -> Result<Rendered, Error> {
        idle(activity)?;
        self.validate_active(&self.active_set(), &Default::default())?;
        self.materialize(self.current(), None, source, codec, limits)
    }

    /// Materialize an exact selection or undo candidate without mutating state.
    pub fn render_selection(
        &self,
        candidate: &Preview,
        source: &mut impl ContentSource,
        codec: &mut impl PromptCodec,
        limits: Limits,
        activity: Activity,
    ) -> Result<Rendered, Error> {
        idle(activity)?;
        self.check_review(&candidate.review)?;
        self.materialize(candidate.snapshot(), None, source, codec, limits)
    }

    /// The new summary is supplied by the trusted host and is hash-verified
    /// just like original content; source originals are not sent twice.
    pub fn render_summary(
        &self,
        candidate: &SummaryPreview,
        source: &mut impl ContentSource,
        codec: &mut impl PromptCodec,
        limits: Limits,
        activity: Activity,
    ) -> Result<Rendered, Error> {
        idle(activity)?;
        self.check_review(&candidate.review)?;
        self.materialize(
            candidate.snapshot(),
            candidate.summary(),
            source,
            codec,
            limits,
        )
    }

    fn verify_rendered(&self, rendered: &Rendered, snapshot: &Snapshot) -> Result<(), Error> {
        if rendered.instance != self.instance
            || rendered.binding != self.ledger.binding
            || rendered.receipt.snapshot != snapshot.fingerprint()
            || digest(&rendered.bytes) != rendered.receipt.serialized_prompt
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub fn record_rendered(
        &mut self,
        rendered: &Rendered,
        activity: Activity,
    ) -> Result<(), Error> {
        idle(activity)?;
        self.verify_rendered(rendered, self.current())?;
        self.record_count(rendered.receipt.clone())
    }

    pub fn commit_rendered_selection(
        &mut self,
        candidate: Preview,
        rendered: &Rendered,
        confirmed: bool,
        activity: Activity,
    ) -> Result<super::Event, Error> {
        idle(activity)?;
        self.verify_rendered(rendered, candidate.snapshot())?;
        self.commit(candidate, rendered.receipt.clone(), confirmed, activity)
    }

    pub fn commit_rendered_summary(
        &mut self,
        candidate: SummaryPreview,
        rendered: &Rendered,
        min_reduction: u64,
        confirmed: bool,
        activity: Activity,
    ) -> Result<super::Event, Error> {
        idle(activity)?;
        self.verify_rendered(rendered, candidate.snapshot())?;
        self.commit_summary(
            candidate,
            rendered.receipt.clone(),
            min_reduction,
            confirmed,
            activity,
        )
    }

    /// Consumes the verified bytes, checks exact count/evidence and the
    /// ordered live grants. No new rendering between review and dispatch.
    pub fn admit_rendered_local(
        &self,
        rendered: Rendered,
        review: &AssemblyReview,
        now_ms: u64,
        confirmed: bool,
        activity: Activity,
    ) -> Result<LocalPrompt, Error> {
        idle(activity)?;
        self.verify_rendered(&rendered, self.current())?;
        let admission = self.admit_local(review, now_ms, confirmed, activity)?;
        if admission.serialized_prompt != rendered.receipt.serialized_prompt
            || !matches!(&rendered.receipt.total, Observation::Measured { value, evidence }
                if *value == admission.input_tokens && evidence == &review.count_evidence)
        {
            return Err(Error::Stale);
        }
        Ok(LocalPrompt {
            admission,
            #[cfg(feature = "llama-http")]
            review: review.clone(),
            bytes: rendered.bytes,
        })
    }

    /// Model limit and effective input limit are deliberately distinct.
    pub fn occupancy(&self) -> Result<Occupancy, Error> {
        let view = self.view()?;
        let budget = view.budget;
        let effective = budget.input_limit()?;
        let measured = match view.prompt {
            Observation::Measured { value, .. } => Some(value),
            _ => None,
        };
        let basis_points = measured.map(|value| u128::from(value) * 10_000 / u128::from(effective));
        Ok(Occupancy {
            budget,
            effective_input: effective,
            measured_input: measured,
            basis_points,
        })
    }
}

/// UI-facing values; over-budget occupation can exceed 100%.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupancy {
    pub budget: Budget,
    pub effective_input: u64,
    pub measured_input: Option<u64>,
    pub basis_points: Option<u128>,
}
