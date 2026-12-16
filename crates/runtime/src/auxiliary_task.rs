//! F22 bounded host-side preparation and postprocessing of reviewed auxiliary
//! models. Tokenization and tensor execution remain the adapter's responsibility.
//! No conversion, device detection, downloads or quality claims are made here.
use crate::accelerator::{self, CompileCacheKey, Digest, Format, Key, Task};
use crate::artifact_cache::OvKey;
use sha2::{Digest as Hash, Sha256};

const MAX_BATCH: usize = 64;
const MAX_TOKENS: u32 = 8192;
const MAX_WIDTH: u32 = 4096;
const MAX_VALUES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidModel,
    InvalidInput,
    Limit,
    Binding,
    OutputShape,
    NonFinite,
    ZeroNorm,
    Tolerance,
    Incomparable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputSpec {
    /// Adapter must supply one already-pooled vector per input, not token states.
    Embedding { dimensions: u32, normalize: bool },
    /// One row of raw logits per input in the reviewed label order.
    Classification { classes: u32 },
    /// One raw relevance score per tokenized query/document pair.
    Reranking,
}

impl OutputSpec {
    fn task(self) -> Task {
        match self {
            Self::Embedding { .. } => Task::Embedding,
            Self::Classification { .. } => Task::Classification,
            Self::Reranking => Task::Reranking,
        }
    }

    fn width(self) -> u32 {
        match self {
            Self::Embedding { dimensions, .. } => dimensions,
            Self::Classification { classes } => classes,
            Self::Reranking => 1,
        }
    }
}

/// Digests come from a trusted review of artifacts and their provenance.
/// Conversion identifies the exact reviewed pipeline (including identity
/// import when no conversion occurred); never infer it from a file extension.
/// The tokenizer digest includes templates, vocabulary and special-token rules.
/// Adapter options bind input layout, pooling/label rules and precision settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub model: Digest,
    pub source: Digest,
    pub conversion: Digest,
    pub precision: Digest,
    pub tokenizer: Digest,
    pub provenance: Digest,
    pub adapter_options: Digest,
    pub format: Format,
    pub vocabulary: u32,
    pub max_tokens: u32,
    pub pad_token: u32,
    pub output: OutputSpec,
}

impl ModelSpec {
    pub fn configuration(self) -> Result<Digest, Error> {
        if [
            self.model,
            self.source,
            self.conversion,
            self.precision,
            self.tokenizer,
            self.provenance,
            self.adapter_options,
        ]
        .contains(&[0; 32])
            || self.vocabulary == 0
            || self.pad_token >= self.vocabulary
            || !(1..=MAX_TOKENS).contains(&self.max_tokens)
            || !(1..=MAX_WIDTH).contains(&self.output.width())
            || matches!(self.output, OutputSpec::Classification { classes: 1 })
        {
            return Err(Error::InvalidModel);
        }

        let mut hash = Sha256::new();
        hash.update(b"rustollama:aux-model:v1\0");
        for digest in [
            self.model,
            self.source,
            self.conversion,
            self.precision,
            self.tokenizer,
            self.provenance,
            self.adapter_options,
        ] {
            hash.update(digest);
        }
        hash.update([match self.format {
            Format::Gguf => 1,
            Format::OpenVinoIr => 2,
        }]);
        let tag = match self.output {
            OutputSpec::Embedding {
                normalize: false, ..
            } => 1,
            OutputSpec::Embedding {
                normalize: true, ..
            } => 2,
            OutputSpec::Classification { .. } => 3,
            OutputSpec::Reranking => 4,
        };
        hash.update([tag]);
        for value in [
            self.vocabulary,
            self.max_tokens,
            self.pad_token,
            self.output.width(),
        ] {
            hash.update(value.to_be_bytes());
        }
        Ok(hash.finalize().into())
    }

    pub fn check_key(self, key: Key) -> Result<(), Error> {
        key.validate().map_err(|_| Error::Binding)?;
        if key.model != self.model
            || key.format != self.format
            || key.task != self.output.task()
            || key.configuration != self.configuration()?
        {
            return Err(Error::Binding);
        }
        Ok(())
    }

    /// Construct the existing scoped cache's reviewed OpenVINO identity.
    /// No cache is opened, artifact compiled or support inferred.
    pub fn cache_key(self, target: CompileCacheKey) -> Result<OvKey, Error> {
        self.check_key(target.target)?;
        if !accelerator::cache_matches(target, target) {
            return Err(Error::Binding);
        }
        Ok(OvKey {
            target,
            source: self.source,
            conversion: self.conversion,
            precision: self.precision,
        })
    }
}

/// Only already-tokenized inputs from the reviewed tokenizer are accepted.
/// Right padding and masks are explicit; no truncation or hidden retokenization.
/// Models requiring extra input tensors need a separate adapter contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    spec: ModelSpec,
    workload: Digest,
    rows: usize,
    columns: usize,
    tokens: Vec<u32>,
    mask: Vec<u8>,
}

impl Prepared {
    pub fn new(spec: ModelSpec, key: Key, inputs: &[&[u32]]) -> Result<Self, Error> {
        spec.check_key(key)?;
        if inputs.is_empty() || inputs.len() > MAX_BATCH {
            return Err(Error::Limit);
        }
        let columns = inputs
            .iter()
            .map(|row| row.len())
            .max()
            .ok_or(Error::InvalidInput)?;
        if columns == 0 || columns > spec.max_tokens as usize {
            return Err(Error::Limit);
        }
        let size = inputs.len().checked_mul(columns).ok_or(Error::Limit)?;
        if size > MAX_VALUES || inputs.len() * spec.output.width() as usize > MAX_VALUES {
            return Err(Error::Limit);
        }
        let mut tokens = Vec::with_capacity(size);
        let mut mask = Vec::with_capacity(size);
        let mut hash = Sha256::new();
        hash.update(b"rustollama:aux-workload:v1\0");
        hash.update(spec.configuration()?);
        hash.update((inputs.len() as u64).to_be_bytes());
        for row in inputs {
            if row.is_empty() || row.iter().any(|token| *token >= spec.vocabulary) {
                return Err(Error::InvalidInput);
            }
            hash.update((row.len() as u64).to_be_bytes());
            for token in *row {
                hash.update(token.to_be_bytes());
            }
            tokens.extend_from_slice(row);
            mask.extend(std::iter::repeat_n(1, row.len()));
            tokens.extend(std::iter::repeat_n(spec.pad_token, columns - row.len()));
            mask.extend(std::iter::repeat_n(0, columns - row.len()));
        }
        Ok(Self {
            spec,
            workload: hash.finalize().into(),
            rows: inputs.len(),
            columns,
            tokens,
            mask,
        })
    }

    pub fn workload(&self) -> Digest {
        self.workload
    }

    pub fn model_spec(&self) -> ModelSpec {
        self.spec
    }

    pub fn output_width(&self) -> usize {
        self.spec.output.width() as usize
    }

    pub fn shape(&self) -> (usize, usize) {
        (self.rows, self.columns)
    }

    pub fn tokens(&self) -> &[u32] {
        &self.tokens
    }

    pub fn attention_mask(&self) -> &[u8] {
        &self.mask
    }

    pub fn check_key(&self, key: Key) -> Result<(), Error> {
        self.spec.check_key(key)
    }

    /// Real numerical postprocessing of adapter-provided values. No probability
    /// or similarity claim is inferred from arbitrary logits or raw scores.
    pub fn finish(&self, effective: Key, values: &[f32]) -> Result<Output, Error> {
        self.check_key(effective)?;
        let width = self.spec.output.width() as usize;
        if values.len() != self.rows * width {
            return Err(Error::OutputShape);
        }
        if values.iter().any(|v| !v.is_finite()) {
            return Err(Error::NonFinite);
        }
        let mut values = values.to_vec();
        let decision = match self.spec.output {
            OutputSpec::Embedding { normalize, .. } => {
                if normalize {
                    for row in values.chunks_exact_mut(width) {
                        let norm = row
                            .iter()
                            .map(|&v| f64::from(v).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        if norm == 0.0 {
                            return Err(Error::ZeroNorm);
                        }
                        for value in row {
                            *value = (f64::from(*value) / norm) as f32;
                        }
                    }
                }
                Decision::Embedding
            }
            OutputSpec::Classification { .. } => {
                let labels = values
                    .chunks_exact(width)
                    .map(|row| {
                        // Width is nonzero. Keep the first label on an exact tie.
                        let mut best = 0;
                        for index in 1..row.len() {
                            if row[index] > row[best] {
                                best = index;
                            }
                        }
                        best
                    })
                    .collect();
                Decision::Classes(labels)
            }
            OutputSpec::Reranking => {
                let mut order: Vec<_> = (0..self.rows).collect();
                // Finite scores only; equal scores preserve input order.
                order.sort_by(|&a, &b| {
                    if values[a] == values[b] {
                        a.cmp(&b)
                    } else {
                        values[b].total_cmp(&values[a])
                    }
                });
                Decision::Ranking(order)
            }
        };
        Ok(Output {
            effective,
            workload: self.workload,
            values,
            decision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Embedding,
    Classes(Vec<usize>),
    Ranking(Vec<usize>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    effective: Key,
    workload: Digest,
    values: Vec<f32>,
    decision: Decision,
}

impl Output {
    pub fn effective(&self) -> Key {
        self.effective
    }

    pub fn workload(&self) -> Digest {
        self.workload
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    pub fn decision(&self) -> &Decision {
        &self.decision
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Comparison {
    pub compared_values: usize,
    pub mismatches: usize,
    pub max_absolute_error: f64,
    pub same_decision: bool,
}

impl Comparison {
    pub fn accepted(self) -> bool {
        self.mismatches == 0 && self.same_decision
    }
}

/// Numeric agreement and decision stability, not task accuracy or physical
/// placement proof. The caller must separately authenticate effective devices,
/// reference dataset, policy and execution evidence.
pub fn compare_cpu(
    reference: &Output,
    candidate: &Output,
    absolute: f64,
    relative: f64,
) -> Result<Comparison, Error> {
    use crate::accelerator::Device;
    if !absolute.is_finite()
        || !relative.is_finite()
        || absolute < 0.0
        || !(0.0..=1.0).contains(&relative)
    {
        return Err(Error::Tolerance);
    }
    let a = reference.effective;
    let b = candidate.effective;
    if a.device != Device::Cpu
        || b.device == Device::Cpu
        || a.node != b.node
        || a.model != b.model
        || a.format != b.format
        || a.configuration != b.configuration
        || a.task != b.task
        || reference.workload != candidate.workload
        || reference.values.len() != candidate.values.len()
    {
        return Err(Error::Incomparable);
    }
    let mut report = Comparison {
        compared_values: reference.values.len(),
        mismatches: 0,
        max_absolute_error: 0.0,
        same_decision: reference.decision == candidate.decision,
    };
    for (&a, &b) in reference.values.iter().zip(&candidate.values) {
        let a = f64::from(a);
        let delta = (a - f64::from(b)).abs();
        report.max_absolute_error = report.max_absolute_error.max(delta);
        if delta > absolute + relative * a.abs() {
            report.mismatches += 1;
        }
    }
    Ok(report)
}
