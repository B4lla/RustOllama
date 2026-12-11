//! F24 provenance verification against independently authenticated node
//! identities and scoped CAS artifacts. No TLS implementation or new CAS.
//! The daemon supplies a bounded read/identity snapshot from F19/F23.
use super::{codec, collector, runner};
use crate::transport::Digest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_NODES_PER_STEP: usize = 32;
pub const MAX_CLAIMS: usize = (2 * super::MAX_REPEATS + 3) * MAX_NODES_PER_STEP;
pub const MAX_PROVENANCE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Drift,
    Missing,
    Integrity,
    Unauthorized,
    Duplicate,
    Stale,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Peer {
    /// Host-defined canonical digest of F19 NodeKey.id, never peer supplied.
    pub node: Digest,
    pub epoch: u64,
    pub spki: Digest,
    pub channel: Digest,
}
impl Peer {
    fn valid(self) -> bool {
        self.epoch > 0
            && [self.node, self.spki, self.channel]
                .into_iter()
                .all(super::present)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimRef {
    pub sequence: u32,
    pub peer: Peer,
    pub receipt: Digest,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub scope: Digest,
    pub campaign: Digest,
    pub root: Digest,
    /// Host observation clock identity (boot), not a node wall clock.
    pub clock: Digest,
    pub claims: Vec<ClaimRef>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attestation {
    pub scope: Digest,
    pub campaign: Digest,
    pub root: Digest,
    pub clock: Digest,
    pub peer: Peer,
    pub step: runner::Step,
    pub raw_digest: Digest,
    pub trace: Digest,
    /// Time of receipt in the authenticated host clock domain.
    pub received_at: u64,
    pub receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Artifact {
    Upstream,
    Physical,
    F21Gate,
    F23Gate,
    F23aFailure,
    Methodology,
    QualityCorpus,
    AggregateBaseline,
    AggregateCandidate,
    Trace,
    CounterScope,
    Placement,
    Quality,
    Strategy,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub scope: Digest,
    pub campaign: Digest,
    pub root: Digest,
    pub sequence: Option<u32>,
    pub variant: Option<Digest>,
}
/// Must be implemented by the trusted daemon, not a remote JSON decoder.
/// The expected participant set comes from the independently reviewed
/// effective placement. Authenticated attestations must come from the peer
/// registry and channel, with epoch/revocation checks at verification time.
/// Artifact validation checks semantics and the original source, not just
/// existence or hash. A snapshot may be prefetched asynchronously by the host.
pub trait Source {
    fn expected_peers(&mut self, context: Context, step: runner::Step) -> Option<Vec<Peer>>;
    fn authenticated(&mut self, scope: Digest, id: Digest) -> Option<Attestation>;
    fn read_scoped(&mut self, scope: Digest, id: Digest, max_bytes: usize) -> Option<Vec<u8>>;
    fn validate_artifact(
        &mut self,
        kind: Artifact,
        context: Context,
        id: Digest,
        bytes: &[u8],
    ) -> bool;
}
fn shape(d: &Document) -> Result<(), Error> {
    if ![d.scope, d.campaign, d.root, d.clock]
        .into_iter()
        .all(super::present)
        || d.claims.is_empty()
        || d.claims.len() > MAX_CLAIMS
    {
        return Err(Error::Invalid);
    }
    let mut previous = None;
    let mut ids = BTreeSet::new();
    for c in &d.claims {
        if c.sequence == 0 || !c.peer.valid() || !super::present(c.receipt) {
            return Err(Error::Invalid);
        }
        let key = (c.sequence, c.peer.node);
        // Sorted order and one claim per node/step, independent of channel.
        if previous.is_some_and(|p| p >= key) || !ids.insert(c.receipt) {
            return Err(Error::Duplicate);
        }
        previous = Some(key);
    }
    Ok(())
}
pub fn encode(d: &Document) -> Result<Vec<u8>, Error> {
    shape(d)?;
    codec::encode("f24-node-provenance", d, MAX_PROVENANCE_BYTES).map_err(|_| Error::Invalid)
}
pub fn decode(bytes: &[u8], expected: Digest) -> Result<Document, Error> {
    if bytes.len() > MAX_PROVENANCE_BYTES {
        return Err(Error::Limit);
    }
    if codec::hash(bytes) != expected {
        return Err(Error::Integrity);
    }
    let d: Document = codec::decode("f24-node-provenance", bytes, MAX_PROVENANCE_BYTES)
        .map_err(|_| Error::Invalid)?;
    shape(&d)?;
    Ok(d)
}
/// Exact bytes written to the existing scoped CAS by the host.
pub fn encode_raw(raw: &collector::Raw) -> Result<Vec<u8>, Error> {
    if raw.peaks.len() > collector::MAX_DOMAINS
        || raw.ttft_samples_micros.len() > collector::MAX_TTFT_PER_RUN
    {
        return Err(Error::Limit);
    }
    codec::encode("f24-raw-receipt", raw, MAX_ARTIFACT_BYTES).map_err(|_| Error::Invalid)
}
pub fn raw_digest(raw: &collector::Raw) -> Result<Digest, Error> {
    Ok(codec::hash(&encode_raw(raw)?))
}
/// Bounded canonical decoding and integrity check, not authentication.
pub fn decode_raw(bytes: &[u8], expected: Digest) -> Result<collector::Raw, Error> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(Error::Limit);
    }
    if codec::hash(bytes) != expected {
        return Err(Error::Integrity);
    }
    let raw: collector::Raw =
        codec::decode("f24-raw-receipt", bytes, MAX_ARTIFACT_BYTES).map_err(|_| Error::Invalid)?;
    if raw.peaks.len() > collector::MAX_DOMAINS
        || raw.ttft_samples_micros.len() > collector::MAX_TTFT_PER_RUN
    {
        return Err(Error::Limit);
    }
    Ok(raw)
}
pub struct Verifier<S> {
    source: S,
    clock: Digest,
    now: u64,
    max_age: u64,
    max_total: u64,
    last_error: Option<Error>,
}
impl<S: Source> Verifier<S> {
    pub fn new(
        source: S,
        clock: Digest,
        now: u64,
        max_age: u64,
        max_total: u64,
    ) -> Result<Self, Error> {
        if !super::present(clock) || max_age == 0 || max_total == 0 || max_total > MAX_TOTAL_BYTES {
            return Err(Error::Invalid);
        }
        Ok(Self {
            source,
            clock,
            now,
            max_age,
            max_total,
            last_error: None,
        })
    }
    pub fn last_error(&self) -> Option<Error> {
        self.last_error
    }
    pub fn into_source(self) -> S {
        self.source
    }
    fn read(
        &mut self,
        scope: Digest,
        id: Digest,
        max: usize,
        left: &mut u64,
    ) -> Result<Vec<u8>, Error> {
        if !super::present(id) {
            return Err(Error::Invalid);
        }
        let limit = max.min(usize::try_from(*left).unwrap_or(usize::MAX));
        if limit == 0 {
            return Err(Error::Limit);
        }
        let bytes = self
            .source
            .read_scoped(scope, id, limit)
            .ok_or(Error::Missing)?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(Error::Limit);
        }
        if codec::hash(&bytes) != id {
            return Err(Error::Integrity);
        }
        *left = left.checked_sub(bytes.len() as u64).ok_or(Error::Limit)?;
        Ok(bytes)
    }
    fn artifact(
        &mut self,
        kind: Artifact,
        context: Context,
        id: Digest,
        left: &mut u64,
    ) -> Result<(), Error> {
        let bytes = self.read(context.scope, id, MAX_ARTIFACT_BYTES, left)?;
        if !self.source.validate_artifact(kind, context, id, &bytes) {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
    pub fn verify(
        &mut self,
        scope: Digest,
        root: Digest,
        provenance: Digest,
        bundle: &collector::Bundle,
        raw: &[collector::Raw],
    ) -> Result<(), Error> {
        if scope != bundle.manifest.key.scope
            || root != bundle.evidence
            || !super::present(root)
            || raw.is_empty()
            || raw.len() > 2 * super::MAX_REPEATS + 3
        {
            return Err(Error::Drift);
        }
        let mut left = self.max_total;
        let bytes = self.read(scope, provenance, MAX_PROVENANCE_BYTES, &mut left)?;
        let doc = decode(&bytes, provenance)?;
        if doc.scope != scope
            || doc.root != root
            || doc.campaign != bundle.campaign
            || doc.clock != self.clock
        {
            return Err(Error::Drift);
        }
        let m = bundle.manifest;
        let base = Context {
            scope,
            campaign: bundle.campaign,
            root,
            sequence: None,
            variant: None,
        };
        for (role, id) in [
            (Artifact::Upstream, bundle.support.upstream),
            (Artifact::Physical, bundle.support.physical),
            (Artifact::F21Gate, m.f21_gate),
            (Artifact::F23Gate, m.f23_gate),
            (Artifact::Methodology, m.methodology),
            (Artifact::QualityCorpus, m.quality_corpus),
            (Artifact::AggregateCandidate, bundle.candidate_aggregate),
        ] {
            self.artifact(role, base, id, &mut left)?;
        }
        if let Some(id) = m.f23a_failure {
            self.artifact(Artifact::F23aFailure, base, id, &mut left)?;
        }
        if let Some(id) = bundle.baseline_aggregate {
            self.artifact(Artifact::AggregateBaseline, base, id, &mut left)?;
        }
        let mut offset = 0usize;
        for (i, r) in raw.iter().enumerate() {
            let step = r.receipt.step;
            if step.sequence != i as u32 + 1
                || step.campaign != bundle.campaign
                || r.actual_variant != step.variant
                || !super::fresh(r.receipt.observed_at, self.now, self.max_age)
            {
                return Err(Error::Drift);
            }
            let context = Context {
                sequence: Some(step.sequence),
                variant: Some(step.variant),
                ..base
            };
            let mut peers = self
                .source
                .expected_peers(context, step)
                .ok_or(Error::Unauthorized)?;
            if peers.is_empty()
                || peers.len() > MAX_NODES_PER_STEP
                || peers.iter().any(|p| !p.valid())
            {
                return Err(Error::Invalid);
            }
            peers.sort_unstable_by_key(|p| p.node);
            if peers.windows(2).any(|p| p[0].node == p[1].node) {
                return Err(Error::Duplicate);
            }
            let end = offset.checked_add(peers.len()).ok_or(Error::Limit)?;
            let claims = doc.claims.get(offset..end).ok_or(Error::Missing)?;
            let digest = raw_digest(r)?;
            for (c, p) in claims.iter().zip(peers) {
                if c.sequence != step.sequence || c.peer != p {
                    return Err(Error::Drift);
                }
                let a = self
                    .source
                    .authenticated(scope, c.receipt)
                    .ok_or(Error::Unauthorized)?;
                if a.scope != scope
                    || a.campaign != bundle.campaign
                    || a.root != root
                    || a.clock != self.clock
                    || a.peer != p
                    || a.step != step
                    || a.raw_digest != digest
                    || a.trace != r.receipt.trace
                    || a.receipt != c.receipt
                {
                    return Err(Error::Drift);
                }
                if a.received_at < r.receipt.observed_at
                    || !super::fresh(a.received_at, self.now, self.max_age)
                {
                    return Err(Error::Stale);
                }
            }
            offset = end;
            for (role, id) in [
                (Artifact::Trace, r.receipt.trace),
                (Artifact::CounterScope, r.counter_scope),
                (Artifact::Placement, r.placement_evidence),
                (Artifact::Quality, r.quality_evidence),
            ] {
                self.artifact(role, context, id, &mut left)?;
            }
            if let Some(id) = r.strategy_evidence {
                self.artifact(Artifact::Strategy, context, id, &mut left)?;
            }
        }
        if offset != doc.claims.len() {
            return Err(Error::Drift);
        }
        Ok(())
    }
}
impl<S: Source> codec::Authority for Verifier<S> {
    fn authorize(
        &mut self,
        scope: Digest,
        root: Digest,
        provenance: Digest,
        bundle: &collector::Bundle,
        raw: &[collector::Raw],
    ) -> bool {
        match self.verify(scope, root, provenance, bundle, raw) {
            Ok(()) => {
                self.last_error = None;
                true
            }
            Err(e) => {
                self.last_error = Some(e);
                false
            }
        }
    }
}
