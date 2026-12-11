//! Native deterministic calculator controls; no expression evaluator,
//! callbacks, generated code, permissions or model/network calls.
use super::{Error, Hash, hash, id};
use std::collections::{BTreeMap, BTreeSet};
const LIMIT: i64 = 1_000_000_000;
const MAX_INPUTS: usize = 16;
const MAX_OPS: usize = 64;
fn bounded(n: i64) -> bool {
    (-LIMIT..=LIMIT).contains(&n)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub id: String,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub initial: i64,
}
impl Input {
    fn accepts(&self, n: i64) -> bool {
        self.step > 0 && (self.min..=self.max).contains(&n) && (n - self.min) % self.step == 0
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand {
    Input(String),
    Prior(String),
    Literal(i64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
    Minimum,
    Maximum,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub operation: Operation,
    pub left: Operand,
    pub right: Operand,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub inputs: Vec<Input>,
    pub steps: Vec<Step>,
    pub output: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u32,
    pub values: BTreeMap<String, i64>,
    pub output: i64,
}
pub struct Calculator {
    spec: Spec,
    view: Snapshot,
}
impl Spec {
    fn validate(&self) -> Result<(), Error> {
        if self.inputs.is_empty()
            || self.inputs.len() > MAX_INPUTS
            || self.steps.is_empty()
            || self.steps.len() > MAX_OPS
        {
            return Err(Error::Limit);
        }
        let mut inputs = BTreeSet::new();
        let mut steps = BTreeSet::new();
        for i in &self.inputs {
            if !id(&i.id)
                || !inputs.insert(i.id.as_str())
                || !bounded(i.min)
                || !bounded(i.max)
                || !bounded(i.step)
                || i.min > i.max
                || !i.accepts(i.initial)
            {
                return Err(Error::Invalid);
            }
        }
        for step in &self.steps {
            if !id(&step.id)
                || inputs.contains(step.id.as_str())
                || steps.contains(step.id.as_str())
            {
                return Err(Error::Invalid);
            }
            for o in [&step.left, &step.right] {
                if !match o {
                    Operand::Input(s) => inputs.contains(s.as_str()),
                    Operand::Prior(s) => steps.contains(s.as_str()),
                    Operand::Literal(n) => bounded(*n),
                } {
                    return Err(Error::Invalid);
                }
            }
            steps.insert(step.id.as_str());
        }
        if !steps.contains(self.output.as_str()) {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn evaluate(&self, values: &BTreeMap<String, i64>) -> Result<i64, Error> {
        let mut prior = BTreeMap::new();
        for s in &self.steps {
            let get = |o: &Operand| match o {
                Operand::Input(k) => values.get(k).copied(),
                Operand::Prior(k) => prior.get(k).copied(),
                Operand::Literal(n) => Some(*n),
            };
            let a = get(&s.left).ok_or(Error::Invalid)?;
            let b = get(&s.right).ok_or(Error::Invalid)?;
            // Integer division truncates toward zero; zero/overflow are errors.
            let n = match s.operation {
                Operation::Add => a.checked_add(b),
                Operation::Subtract => a.checked_sub(b),
                Operation::Multiply => a.checked_mul(b),
                Operation::Divide => a.checked_div(b),
                Operation::Minimum => Some(a.min(b)),
                Operation::Maximum => Some(a.max(b)),
            }
            .filter(|n| bounded(*n))
            .ok_or(Error::Limit)?;
            prior.insert(s.id.clone(), n);
        }
        prior.get(&self.output).copied().ok_or(Error::Invalid)
    }
}
impl Calculator {
    pub fn new(spec: Spec) -> Result<Self, Error> {
        spec.validate()?;
        let values = spec
            .inputs
            .iter()
            .map(|i| (i.id.clone(), i.initial))
            .collect();
        let output = spec.evaluate(&values)?;
        Ok(Self {
            spec,
            view: Snapshot {
                revision: 0,
                values,
                output,
            },
        })
    }
    pub fn view(&self) -> &Snapshot {
        &self.view
    }
    /// Revision is only local UI state. Changes are atomic, never
    /// authorize a tool or change a conversation.
    pub fn update(&mut self, expected: u32, changes: &[(String, i64)]) -> Result<&Snapshot, Error> {
        if expected != self.view.revision {
            return Err(Error::Stale);
        }
        if changes.is_empty() || changes.len() > MAX_INPUTS {
            return Err(Error::Limit);
        }
        let mut seen = BTreeSet::new();
        let mut values = self.view.values.clone();
        for (k, v) in changes {
            let input = self
                .spec
                .inputs
                .iter()
                .find(|i| i.id == *k)
                .ok_or(Error::Invalid)?;
            if !seen.insert(k) || !input.accepts(*v) {
                return Err(Error::Invalid);
            }
            values.insert(k.clone(), *v);
        }
        let output = self.spec.evaluate(&values)?;
        let revision = expected.checked_add(1).ok_or(Error::Limit)?;
        self.view = Snapshot {
            revision,
            values,
            output,
        };
        Ok(&self.view)
    }
    /// Stable local result digest, not a measured fact or permission.
    pub fn value_digest(&self) -> Hash {
        let mut b = b"artifact-calculator-value-v1\0".to_vec();
        for (k, v) in &self.view.values {
            b.extend_from_slice(&(k.len() as u64).to_be_bytes());
            b.extend_from_slice(k.as_bytes());
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&self.view.output.to_be_bytes());
        hash(&b)
    }
}
