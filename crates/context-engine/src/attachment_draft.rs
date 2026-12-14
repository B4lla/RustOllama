//! Native UI-facing attachment draft state, independent of widget toolkit.
//! No filesystem/clipboard reads, CAS writes, auto-import or provider send.
//! All candidates and classifications originate from the trusted host.
use crate::retrieval::{Label, SourceRef};
use crate::{Hash, Scope};
use std::collections::{BTreeMap, BTreeSet};
const MAX_ITEMS: usize = 128;
const MAX_ITEM_BYTES: u64 = 32 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Missing,
    Duplicate,
    NotReviewed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Picker,
    Drop,
    Clipboard,
    Workspace,
    Diff,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Text,
    Image,
    Pdf,
    Folder,
    Diff,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    ApprovedLocal,
    Unknown,
    Ignored,
    Sensitive,
    Revoked,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: Label,
    pub source: SourceRef,
    pub origin: Origin,
    pub media: Media,
    /// Folder references have no byte count; never treat as full selection.
    pub bytes: Option<u64>,
    pub status: Status,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Reference,
    LocalPreview,
    LocalIndex,
    LocalVision,
    LocalOcr,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub candidate: Candidate,
    pub intent: Intent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub binding: Hash,
    pub verified_local_vision: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub revision: u64,
    pub generation: u64,
}
#[derive(Debug)]
pub struct Reviewed {
    scope: Scope,
    token: Token,
    model: Model,
    choices: Vec<Choice>,
    known_bytes: u64,
}
impl Reviewed {
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }
    pub fn known_bytes(&self) -> u64 {
        self.known_bytes
    }
    pub fn token(&self) -> Token {
        self.token
    }
    pub fn model(&self) -> Model {
        self.model
    }
}
pub struct Draft {
    scope: Scope,
    token: Token,
    model: Model,
    limit: u64,
    candidates: BTreeMap<Label, Candidate>,
    selected: BTreeMap<Label, Intent>,
}
fn validate(c: &Candidate) -> Result<(), Error> {
    match (c.media, c.bytes) {
        (Media::Folder, None) => {}
        (Media::Folder, Some(_)) | (_, None) => return Err(Error::Invalid),
        (_, Some(n)) if n == 0 || n > MAX_ITEM_BYTES => return Err(Error::Capacity),
        _ => {}
    }
    if c.source.hash == [0; 32] {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn supported(c: &Candidate, m: Model, i: Intent) -> bool {
    match i {
        Intent::Reference => true,
        Intent::LocalPreview => c.media != Media::Folder,
        Intent::LocalIndex => matches!(c.media, Media::Text | Media::Pdf),
        Intent::LocalVision => c.media == Media::Image && m.verified_local_vision,
        Intent::LocalOcr => matches!(c.media, Media::Image | Media::Pdf),
    }
}
impl Draft {
    pub fn new(scope: Scope, revision: u64, model: Model, limit: u64) -> Result<Self, Error> {
        if model.binding == [0; 32] || limit == 0 || limit > MAX_ITEM_BYTES * MAX_ITEMS as u64 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            token: Token {
                revision,
                generation: 0,
            },
            model,
            limit,
            candidates: BTreeMap::new(),
            selected: BTreeMap::new(),
        })
    }
    pub fn token(&self) -> Token {
        self.token
    }
    fn check(&self, scope: &Scope, token: Token) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if token != self.token {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn advance(&mut self) -> Result<(), Error> {
        self.token.generation = self
            .token
            .generation
            .checked_add(1)
            .ok_or(Error::Capacity)?;
        Ok(())
    }
    /// Replace catalog from a fresh host snapshot. Old selections survive
    /// only when exact identity/status is unchanged and intent still valid.
    pub fn refresh(
        &mut self,
        scope: &Scope,
        token: Token,
        revision: u64,
        model: Model,
        items: Vec<Candidate>,
    ) -> Result<Token, Error> {
        self.check(scope, token)?;
        if revision < token.revision || model.binding == [0; 32] {
            return Err(Error::Stale);
        }
        if items.len() > MAX_ITEMS {
            return Err(Error::Capacity);
        }
        let mut next = BTreeMap::new();
        for c in items {
            validate(&c)?;
            if next.insert(c.id.clone(), c).is_some() {
                return Err(Error::Duplicate);
            }
        }
        self.advance()?;
        let old_model = self.model;
        self.selected.retain(|id, intent| {
            next.get(id).is_some_and(|c| {
                self.candidates.get(id) == Some(c)
                    && c.status == Status::ApprovedLocal
                    && supported(c, model, *intent)
                    && (*intent != Intent::LocalVision || old_model == model)
            })
        });
        self.candidates = next;
        self.model = model;
        self.token.revision = revision;
        Ok(self.token)
    }
    pub fn candidates(&self, scope: &Scope, token: Token) -> Result<Vec<&Candidate>, Error> {
        self.check(scope, token)?;
        Ok(self.candidates.values().collect())
    }
    pub fn choose(
        &mut self,
        scope: &Scope,
        token: Token,
        id: &Label,
        intent: Intent,
    ) -> Result<Token, Error> {
        self.check(scope, token)?;
        let c = self.candidates.get(id).ok_or(Error::Missing)?;
        if c.status != Status::ApprovedLocal || !supported(c, self.model, intent) {
            return Err(Error::Denied);
        }
        let mut bytes = c.bytes.unwrap_or(0);
        for other in self.selected.keys().filter(|x| *x != id) {
            bytes = bytes
                .checked_add(
                    self.candidates
                        .get(other)
                        .ok_or(Error::Missing)?
                        .bytes
                        .unwrap_or(0),
                )
                .ok_or(Error::Capacity)?;
        }
        if bytes > self.limit {
            return Err(Error::Capacity);
        }
        if self.selected.get(id) == Some(&intent) {
            return Ok(self.token);
        }
        self.advance()?;
        self.selected.insert(id.clone(), intent);
        Ok(self.token)
    }
    pub fn remove(&mut self, scope: &Scope, token: Token, id: &Label) -> Result<Token, Error> {
        self.check(scope, token)?;
        if self.selected.contains_key(id) {
            self.advance()?;
            self.selected.remove(id);
        }
        Ok(self.token)
    }
    /// User review of exact local choices. Does not grant access or upload.
    pub fn review(&self, scope: &Scope, token: Token) -> Result<Reviewed, Error> {
        self.check(scope, token)?;
        if self.selected.is_empty() {
            return Err(Error::NotReviewed);
        }
        let mut choices = Vec::new();
        let mut known_bytes = 0u64;
        let mut seen = BTreeSet::new();
        for (id, intent) in &self.selected {
            let c = self.candidates.get(id).ok_or(Error::Missing)?;
            if c.status != Status::ApprovedLocal || !supported(c, self.model, *intent) {
                return Err(Error::Denied);
            }
            // Avoid two aliases selecting the exact same label+hash.
            if !seen.insert((c.source.label.clone(), c.source.hash)) {
                return Err(Error::Duplicate);
            }
            known_bytes = known_bytes
                .checked_add(c.bytes.unwrap_or(0))
                .ok_or(Error::Capacity)?;
            choices.push(Choice {
                candidate: c.clone(),
                intent: *intent,
            });
        }
        if known_bytes > self.limit {
            return Err(Error::Capacity);
        }
        Ok(Reviewed {
            scope: scope.clone(),
            token,
            model: self.model,
            choices,
            known_bytes,
        })
    }
    /// Consume reviewed plan only after host verifies each current authority.
    /// No permission inferred from this plan; no provider export route.
    pub fn consume(
        &self,
        scope: &Scope,
        reviewed: Reviewed,
        mut authorized: impl FnMut(&Choice) -> bool,
    ) -> Result<Vec<Choice>, Error> {
        self.check(scope, reviewed.token)?;
        if reviewed.scope != self.scope || reviewed.model != self.model {
            return Err(Error::Stale);
        }
        let current = self.review(scope, reviewed.token)?;
        if current.choices != reviewed.choices {
            return Err(Error::Stale);
        }
        if reviewed.choices.iter().any(|c| !authorized(c)) {
            return Err(Error::Denied);
        }
        Ok(reviewed.choices)
    }
}
