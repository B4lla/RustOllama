//! Scoped bounded LRU of host-measured serialized fragment counts.
//! Not a tokenizer. Fragment counts are non-additive and never prove the
//! final prompt fits. No raw bytes, secrets, KV or billing data.
use super::{Binding, Error, Hash, Scope};
use ai_domain::{EvidenceId, Observation};
use std::collections::BTreeMap;
const MAX_ENTRIES: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    model: Hash,
    tokenizer: Hash,
    template: Hash,
    fragment: Hash,
}
impl Key {
    fn new(binding: Binding, fragment: Hash) -> Result<Self, Error> {
        if [
            binding.model,
            binding.tokenizer,
            binding.template_and_tools,
            fragment,
        ]
        .contains(&[0; 32])
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            model: binding.model,
            tokenizer: binding.tokenizer,
            template: binding.template_and_tools,
            fragment,
        })
    }
}
#[derive(Debug, Clone)]
struct Entry {
    tokens: u64,
    evidence: EvidenceId,
    used: u64,
}
pub struct Cache {
    scope: Scope,
    capacity: usize,
    clock: u64,
    entries: BTreeMap<Key, Entry>,
}
impl Cache {
    pub fn new(scope: Scope, capacity: usize) -> Result<Self, Error> {
        if !(1..=MAX_ENTRIES).contains(&capacity) {
            return Err(Error::Capacity);
        }
        Ok(Self {
            scope,
            capacity,
            clock: 0,
            entries: BTreeMap::new(),
        })
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    fn tick(&mut self, scope: &Scope) -> Result<u64, Error> {
        if scope != &self.scope {
            return Err(Error::Protected);
        }
        self.clock = self.clock.checked_add(1).ok_or(Error::Overflow)?;
        Ok(self.clock)
    }
    pub fn record(
        &mut self,
        scope: &Scope,
        binding: Binding,
        fragment: Hash,
        count: Observation<u64>,
    ) -> Result<(), Error> {
        let key = Key::new(binding, fragment)?;
        let Observation::Measured { value, evidence } = count else {
            return Err(Error::UnknownCount);
        };
        let used = self.tick(scope)?;
        if let Some(old) = self.entries.get_mut(&key) {
            if old.tokens != value {
                return Err(Error::Stale);
            }
            old.used = used;
            return Ok(());
        }
        if self.entries.len() == self.capacity {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k)
                .ok_or(Error::Missing)?;
            self.entries.remove(&victim);
        }
        self.entries.insert(
            key,
            Entry {
                tokens: value,
                evidence,
                used,
            },
        );
        Ok(())
    }
    /// A fragment measured independently can only be an estimated
    /// attribution in a combined prompt (token boundaries may merge).
    pub fn get(
        &mut self,
        scope: &Scope,
        binding: Binding,
        fragment: Hash,
    ) -> Result<Observation<u64>, Error> {
        let key = Key::new(binding, fragment)?;
        let used = self.tick(scope)?;
        Ok(match self.entries.get_mut(&key) {
            Some(e) => {
                e.used = used;
                Observation::Estimated {
                    value: e.tokens,
                    method: e.evidence.clone(),
                }
            }
            None => Observation::Unknown,
        })
    }
    /// On rebind/revocation the host can explicitly discard unrelated keys.
    pub fn retain_binding(&mut self, scope: &Scope, binding: Binding) -> Result<(), Error> {
        Key::new(binding, [1; 32])?;
        self.tick(scope)?;
        self.entries.retain(|k, _| {
            k.model == binding.model
                && k.tokenizer == binding.tokenizer
                && k.template == binding.template_and_tools
        });
        Ok(())
    }
    pub fn clear(&mut self, scope: &Scope) -> Result<(), Error> {
        self.tick(scope)?;
        self.entries.clear();
        Ok(())
    }
}
