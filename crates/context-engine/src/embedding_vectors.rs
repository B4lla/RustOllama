//! Local embedding math and immutable model/configuration binding.
//! No inference, network access, tokenizer or automatic model selection.
use crate::Hash;
use crate::retrieval::content_hash;

pub const MAX_DIMENSIONS: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Capacity,
    NonFinite,
    ZeroNorm,
    Mismatch,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub model: Hash,
    pub configuration: Hash,
    pub dimensions: usize,
}
impl Binding {
    pub fn validate(self) -> Result<(), Error> {
        if self.model == [0; 32]
            || self.configuration == [0; 32]
            || !(1..=MAX_DIMENSIONS).contains(&self.dimensions)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
/// Vectors intentionally not Debug. Embeddings can disclose source information.
pub struct Vector {
    binding: Binding,
    values: Vec<f32>,
}
impl Vector {
    pub fn new(binding: Binding, values: Vec<f32>) -> Result<Self, Error> {
        binding.validate()?;
        if values.len() != binding.dimensions {
            return Err(Error::Mismatch);
        }
        if values.iter().any(|v| !v.is_finite()) {
            return Err(Error::NonFinite);
        }
        let norm = values
            .iter()
            .map(|x| f64::from(*x).powi(2))
            .sum::<f64>()
            .sqrt();
        if norm == 0.0 || !norm.is_finite() {
            return Err(Error::ZeroNorm);
        }
        let values = values
            .into_iter()
            .map(|v| (f64::from(v) / norm) as f32)
            .collect::<Vec<_>>();
        Ok(Self { binding, values })
    }
    pub fn binding(&self) -> Binding {
        self.binding
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        self.values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    pub fn from_bytes(binding: Binding, bytes: &[u8]) -> Result<Self, Error> {
        binding.validate()?;
        if bytes.len() != binding.dimensions * 4 {
            return Err(Error::Mismatch);
        }
        let mut values = Vec::with_capacity(binding.dimensions);
        for b in bytes.chunks_exact(4) {
            let arr: [u8; 4] = b.try_into().map_err(|_| Error::Mismatch)?;
            values.push(f32::from_le_bytes(arr));
        }
        // Serialized vectors must already be normalized; don't silently repair.
        if values.iter().any(|v| !v.is_finite()) {
            return Err(Error::NonFinite);
        }
        let norm = values.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
        if (norm - 1.0).abs() > 1e-5 {
            return Err(Error::Invalid);
        }
        Ok(Self { binding, values })
    }
    pub fn cosine(&self, other: &Self) -> Result<f64, Error> {
        if self.binding != other.binding {
            return Err(Error::Mismatch);
        }
        Ok(self
            .values
            .iter()
            .zip(&other.values)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum::<f64>()
            .clamp(-1.0, 1.0))
    }
}
/// Result of a trusted local producer, bound to exact bytes of its input.
pub struct Receipt {
    input: Hash,
    vector: Vector,
}
impl Receipt {
    pub fn new(input: Hash, vector: Vector) -> Self {
        Self { input, vector }
    }
    pub fn input(&self) -> Hash {
        self.input
    }
    pub fn vector(&self) -> &Vector {
        &self.vector
    }
    pub fn matches_input(&self, input: &[u8]) -> bool {
        self.input == content_hash(input)
    }
}
