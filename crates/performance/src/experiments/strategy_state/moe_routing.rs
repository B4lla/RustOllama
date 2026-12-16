//! D201 exact token-level routing comparison. The original model's router
//! stays authoritative; this module never selects experts or changes weights.
use super::{Error, Session, moe, present};
use crate::transport::Digest;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TOKENS: u64 = 8192;
pub const MAX_ASSIGNMENTS: usize = 262_144;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selected {
    pub expert: u32,
    /// Exact upstream gate coefficient representation after agreed normalization.
    pub gate_bits: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub token: u64,
    pub layer: u32,
    pub input: Digest,
    pub selected: Vec<Selected>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub session: Session,
    pub router: Digest,
    pub placement: Digest,
    pub corpus: Digest,
    pub reference_receipt: Digest,
    pub candidate_receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub report: moe::Report,
    pub distinct_activated_experts: u64,
    pub per_token_weight_streaming: bool,
}
/// Reference and candidate traces must independently be captured/authenticated
/// from the original router and exact effective placement. Aggregate counts
/// alone cannot detect swapped experts for different tokens.
pub trait Authority {
    fn verify(
        &mut self,
        c: Context,
        reference: &[Route],
        candidate: &[Route],
        observations: &[moe::Observation],
    ) -> bool;
}
pub fn compare(
    plan: &moe::Plan,
    c: Context,
    tokens: u64,
    reference: &[Route],
    candidate: &[Route],
    observations: &[moe::Observation],
    authority: &mut impl Authority,
) -> Result<Summary, Error> {
    if tokens == 0
        || tokens > MAX_TOKENS
        || ![c.corpus, c.reference_receipt, c.candidate_receipt]
            .into_iter()
            .all(present)
        || c.reference_receipt == c.candidate_receipt
    {
        return Err(Error::Invalid);
    }
    let layers = plan.routing_layers();
    let expected = (tokens as usize)
        .checked_mul(layers.len())
        .ok_or(Error::Overflow)?;
    if expected > MAX_ASSIGNMENTS || reference.len() != expected || candidate.len() != expected {
        return Err(Error::Routing);
    }
    let per_token = layers.iter().try_fold(0usize, |sum, l| {
        sum.checked_add(l.top_k as usize).ok_or(Error::Overflow)
    })?;
    if (tokens as usize)
        .checked_mul(per_token)
        .ok_or(Error::Overflow)?
        > MAX_ASSIGNMENTS
    {
        return Err(Error::Budget);
    }
    let mut counts = BTreeMap::<moe::ExpertId, u64>::new();
    let mut n = 0usize;
    for token in 0..tokens {
        for layer in &layers {
            let r = &reference[n];
            let v = &candidate[n];
            n += 1;
            if r.token != token
                || r.layer != layer.id
                || !present(r.input)
                || r != v
                || r.selected.len() != layer.top_k as usize
            {
                return Err(Error::Routing);
            }
            let mut selected = BTreeSet::new();
            for s in &r.selected {
                if s.expert >= layer.experts
                    || !selected.insert(s.expert)
                    || !f32::from_bits(s.gate_bits).is_finite()
                {
                    return Err(Error::Routing);
                }
                let count = counts
                    .entry(moe::ExpertId {
                        layer: layer.id,
                        expert: s.expert,
                    })
                    .or_default();
                *count = count.checked_add(1).ok_or(Error::Overflow)?;
            }
        }
    }
    let report = plan.observe(
        c.session,
        c.router,
        c.placement,
        c.candidate_receipt,
        tokens,
        observations,
    )?;
    for o in observations {
        if o.activations != counts.get(&o.id).copied().unwrap_or(0) {
            return Err(Error::Routing);
        }
    }
    if !authority.verify(c, reference, candidate, observations) {
        return Err(Error::Unconfirmed);
    }
    Ok(Summary {
        report,
        distinct_activated_experts: counts.len() as u64,
        per_token_weight_streaming: observations.iter().any(|o| o.per_token_remote_weights),
    })
}

/// Non-clone authenticated routing evidence; unlike Summary, callers cannot
/// construct this directly from aggregate counts. No physical cleanup claim.
#[derive(Debug)]
pub struct VerifiedRouting {
    context: Context,
    summary: Summary,
    target_1gbe: bool,
}
impl VerifiedRouting {
    pub fn context(&self) -> Context {
        self.context
    }
    pub fn summary(&self) -> Summary {
        self.summary
    }
    pub fn target_1gbe(&self) -> bool {
        self.target_1gbe
    }
}
pub fn verify_routing(
    plan: &moe::Plan,
    c: Context,
    tokens: u64,
    reference: &[Route],
    candidate: &[Route],
    observations: &[moe::Observation],
    authority: &mut impl Authority,
) -> Result<VerifiedRouting, Error> {
    let summary = compare(
        plan,
        c,
        tokens,
        reference,
        candidate,
        observations,
        authority,
    )?;
    Ok(VerifiedRouting {
        context: c,
        summary,
        target_1gbe: plan.target_1gbe(),
    })
}
