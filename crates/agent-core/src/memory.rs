//! F15 laboratory: explicit, bounded memory records. No retrieval or injection,
//! persistence, embeddings, secrets handling or secure erase guarantee.
use crate::delegation::{Error, id_ok, text_ok};
use ai_domain::EvidenceId;
use ai_tool_broker::Scope;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Episodic,
    Semantic,
}
#[derive(Debug, Clone)]
pub struct Record {
    pub id: String,
    pub content: String,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
}
/// A store is either one exact session or one opt-in project (no conversation).
/// Project access requires a host-verified current consent on every operation.
pub struct Memory {
    scope: Scope,
    kind: Kind,
    enabled: bool,
    entries: BTreeMap<String, Record>,
    now: u64,
    max_entries: usize,
    max_bytes: usize,
    max_ttl_ms: u64,
}
impl Memory {
    pub fn new(
        scope: Scope,
        kind: Kind,
        max_entries: usize,
        max_bytes: usize,
        max_ttl_ms: u64,
    ) -> Result<Self, Error> {
        if scope.project.is_none()
            || (scope.conversation.is_some() != (kind == Kind::Episodic))
            || !(1..=1024).contains(&max_entries)
            || !(1..=1_048_576).contains(&max_bytes)
            || max_ttl_ms == 0
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            kind,
            enabled: kind == Kind::Episodic,
            entries: BTreeMap::new(),
            now: 0,
            max_entries,
            max_bytes,
            max_ttl_ms,
        })
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        if *scope != self.scope {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub fn set_consent(&mut self, scope: &Scope, enabled: bool) -> Result<(), Error> {
        self.check(scope)?;
        if self.kind != Kind::Semantic {
            return Err(Error::State);
        }
        self.enabled = enabled;
        if !enabled {
            self.entries.clear();
        }
        Ok(())
    }
    /// Host advances time before access; expiry is logical removal, not disk erasure.
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        self.entries.retain(|_, r| r.expires_ms > now);
        Ok(())
    }
    fn access(&self, scope: &Scope, consent: bool) -> Result<(), Error> {
        self.check(scope)?;
        if !self.enabled || (self.kind == Kind::Semantic && !consent) {
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Create-only unless caller explicitly supplies the old evidence reference.
    /// All mutations and evidence references are supplied by the trusted host.
    pub fn put(
        &mut self,
        scope: &Scope,
        consent: bool,
        record: Record,
        replaces: Option<&EvidenceId>,
    ) -> Result<(), Error> {
        self.access(scope, consent)?;
        if !id_ok(&record.id)
            || !text_ok(&record.content, self.max_bytes)
            || record.expires_ms <= self.now
            || record.expires_ms - self.now > self.max_ttl_ms
        {
            return Err(Error::Invalid);
        }
        let old = self.entries.get(&record.id);
        match (old, replaces) {
            (Some(r), Some(expected))
                if r.evidence == *expected && r.evidence != record.evidence =>
            {
                ()
            }
            (Some(_), None) => return Err(Error::Duplicate),
            (None, None) => (),
            _ => return Err(Error::Stale),
        }
        let bytes: usize = self.entries.values().map(|r| r.content.len()).sum();
        if (old.is_none() && self.entries.len() >= self.max_entries)
            || bytes - old.map_or(0, |r| r.content.len()) + record.content.len() > self.max_bytes
        {
            return Err(Error::Limit);
        }
        self.entries.insert(record.id.clone(), record);
        Ok(())
    }
    pub fn get(&self, scope: &Scope, consent: bool, id: &str) -> Result<&Record, Error> {
        self.access(scope, consent)?;
        self.entries.get(id).ok_or(Error::Missing)
    }
    pub fn delete(&mut self, scope: &Scope, id: &str) -> Result<(), Error> {
        self.check(scope)?;
        self.entries.remove(id).map(|_| ()).ok_or(Error::Missing)
    }
}
