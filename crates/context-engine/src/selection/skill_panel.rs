//! Read-only bridge to the reviewed F10 per-turn context. Never parse a
//! skill name or version from arbitrary history, and never confer authority.
//! Revalidate the live library, instruction candidates, activation and
//! resource selection for every capture/page. Host owns the chat lease.
use super::{
    Session,
    dashboard::{CapacityReport, IncludedCapture, Origin, OriginRecord, PageResult, PanelAccess},
    panel::{Cursor, Filter, Sort},
};
use crate::{Category, Error, Hash, Item, MAX_ITEMS, Scope};
use ai_agent_core::skills::{
    self, instructions,
    library::{
        Library,
        context::{self, SkillRequest, TurnContext},
    },
};
use ai_domain::EvidenceId;
use std::collections::{BTreeMap, BTreeSet};

/// Separate host proof that this exact F10 origin is the recorded source
/// of the immutable F07 item (not merely identical text).
pub struct SourceIdentity<'a> {
    pub origin: &'a context::Origin,
    pub library_revision: u64,
    pub instruction_plan: Hash,
    pub package_review: Option<&'a str>,
}
pub trait SkillPanelAuthorization: PanelAccess {
    fn authorize_source(
        &mut self,
        scope: &Scope,
        item: &Item,
        source: SourceIdentity<'_>,
    ) -> Result<(), Error>;
}
pub struct ReviewedTurn<'a> {
    pub library: &'a Library,
    pub context: &'a TurnContext,
    pub candidates: &'a [instructions::Candidate<'a>],
    pub requests: &'a [SkillRequest<'a>],
    /// In exact F10 fragment order. These IDs come from the host's immutable
    /// context ingestion receipt, not from an untrusted UI command.
    pub item_ids: &'a [String],
}
fn error(e: skills::Error) -> Error {
    match e {
        skills::Error::Invalid => Error::Invalid,
        skills::Error::Limit => Error::Capacity,
        skills::Error::Collision => Error::Duplicate,
        skills::Error::Unavailable => Error::Protected,
        skills::Error::Stale | skills::Error::Integrity => Error::Stale,
    }
}
struct Entry<'a> {
    record: OriginRecord,
    source: &'a context::Origin,
    review: Option<&'a str>,
}
struct Access<'a, A> {
    base: &'a mut A,
    scope: &'a Scope,
    snapshot: Hash,
    instance: u64,
    library_revision: u64,
    instruction_plan: Hash,
    entries: BTreeMap<String, Entry<'a>>,
}
impl<A: SkillPanelAuthorization> PanelAccess for Access<'_, A> {
    fn authorize_snapshot(
        &mut self,
        scope: &Scope,
        snapshot: Hash,
        instance: u64,
    ) -> Result<EvidenceId, Error> {
        if self.scope != scope || self.snapshot != snapshot || self.instance != instance {
            return Err(Error::Stale);
        }
        self.base.authorize_snapshot(scope, snapshot, instance)
    }
    fn origin(&mut self, scope: &Scope, item: &Item) -> Result<Option<OriginRecord>, Error> {
        if scope != self.scope {
            return Err(Error::Protected);
        }
        let base = self.base.origin(scope, item)?;
        let Some(entry) = self.entries.get(&item.id) else {
            return Ok(base);
        };
        self.base.authorize_source(
            scope,
            item,
            SourceIdentity {
                origin: entry.source,
                library_revision: self.library_revision,
                instruction_plan: self.instruction_plan,
                package_review: entry.review,
            },
        )?;
        if base.is_some_and(|r| r != entry.record) {
            return Err(Error::Stale);
        }
        Ok(Some(entry.record.clone()))
    }
}
fn validate_turn(session: &Session, scope: &Scope, turn: &ReviewedTurn<'_>) -> Result<(), Error> {
    if scope != &session.ledger.scope {
        return Err(Error::Protected);
    }
    let actual = &turn.context.instruction_plan().scope;
    if actual.owner != scope.owner
        || actual.workspace != scope.workspace
        || actual.project != scope.project
        || actual.conversation.as_ref() != Some(&scope.conversation)
    {
        return Err(Error::Protected);
    }
    if turn.item_ids.len() != turn.context.fragments().len() || turn.item_ids.len() > MAX_ITEMS {
        return Err(Error::Invalid);
    }
    turn.context
        .revalidate(turn.library, turn.candidates, turn.requests)
        .map_err(error)
}
fn entries<'a>(
    session: &Session,
    turn: &ReviewedTurn<'a>,
) -> Result<BTreeMap<String, Entry<'a>>, Error> {
    let active = session.active_set();
    let mut ids = BTreeSet::new();
    let mut entries = BTreeMap::new();
    for (id, fragment) in turn.item_ids.iter().zip(turn.context.fragments()) {
        if !ids.insert(id) {
            return Err(Error::Duplicate);
        }
        let item = session.item(id).ok_or(Error::Missing)?;
        let hint = session.hints.get(id).ok_or(Error::Missing)?;
        if !active.contains(id)
            || session.stale(id)?
            || item.content != fragment.sha256
            || item.bytes != u64::try_from(fragment.text.len()).map_err(|_| Error::Overflow)?
        {
            return Err(Error::Stale);
        }
        let (detail, review) = match &fragment.origin {
            context::Origin::Instruction(reference) => {
                if item.category != Category::ProjectInstructions
                    || reference.sha256 != fragment.sha256
                {
                    return Err(Error::Protected);
                }
                let level = match reference.level {
                    instructions::Level::Global => "global",
                    instructions::Level::Workspace => "workspace",
                    instructions::Level::Project => "project",
                    instructions::Level::Directory => "directory",
                };
                (
                    Origin::Instruction {
                        label: format!("AGENTS.md ({level}) - {}", reference.origin),
                    },
                    None,
                )
            }
            context::Origin::Skill(name) | context::Origin::Resource { skill: name, .. } => {
                if item.category != Category::Skill {
                    return Err(Error::Protected);
                }
                let review = turn
                    .library
                    .reviews()
                    .find(|r| &r.header.name == name)
                    .ok_or(Error::Stale)?;
                // Version is optional manifest metadata, never the review
                // digest masquerading as a release version.
                let version = review.header.metadata.get("version").cloned();
                let detail = match &fragment.origin {
                    context::Origin::Skill(_) => Origin::Skill {
                        name: name.clone(),
                        version,
                    },
                    context::Origin::Resource { path, .. } => Origin::SkillResource {
                        name: name.clone(),
                        relative_label: path.clone(),
                        version,
                    },
                    _ => return Err(Error::Invalid),
                };
                (detail, Some(review.review_sha256.as_str()))
            }
        };
        entries.insert(
            id.clone(),
            Entry {
                record: OriginRecord {
                    content: item.content,
                    origin: item.origin.clone(),
                    revision: hint.revision,
                    detail,
                },
                source: &fragment.origin,
                review,
            },
        );
    }
    Ok(entries)
}
impl Session {
    /// Capture all current included lists with verified F10 provenance.
    /// No source bodies or full manifests are serialized.
    pub fn capture_with_skills(
        &self,
        scope: &Scope,
        access: &mut impl SkillPanelAuthorization,
        turn: &ReviewedTurn<'_>,
        capacity: Option<&CapacityReport>,
        page_size: usize,
    ) -> Result<IncludedCapture, Error> {
        validate_turn(self, scope, turn)?;
        let mut access = Access {
            base: access,
            scope,
            snapshot: self.current().fingerprint(),
            instance: self.instance,
            library_revision: turn.context.library_revision(),
            instruction_plan: turn.context.instruction_plan().plan_sha256,
            entries: entries(self, turn)?,
        };
        self.capture_included(scope, &mut access, capacity, page_size)
    }

    /// Subsequent instruction pages must revalidate the F10 turn and all
    /// metadata grants; opaque cursor belongs to the same snapshot.
    pub fn skill_panel_page(
        &self,
        scope: &Scope,
        access: &mut impl SkillPanelAuthorization,
        turn: &ReviewedTurn<'_>,
        limit: usize,
        cursor: Option<Cursor>,
    ) -> Result<PageResult, Error> {
        validate_turn(self, scope, turn)?;
        let mut access = Access {
            base: access,
            scope,
            snapshot: self.current().fingerprint(),
            instance: self.instance,
            library_revision: turn.context.library_revision(),
            instruction_plan: turn.context.instruction_plan().plan_sha256,
            entries: entries(self, turn)?,
        };
        self.dashboard_page(
            scope,
            &mut access,
            Filter::IncludedInstructions,
            Sort::LedgerOrder,
            limit,
            cursor,
        )
    }
}

/// Toolkit-neutral source for a reviewed F10 turn. The host can construct a
/// short-lived adapter per request under its authenticated session lease.
/// The regular file page uses the same base access, while the instruction
/// page revalidates the library, candidates and requests every time.
pub struct ReviewedSource<'a, A: SkillPanelAuthorization> {
    pub session: &'a Session,
    pub scope: &'a Scope,
    pub access: &'a mut A,
    pub turn: &'a ReviewedTurn<'a>,
    pub capacity: Option<&'a CapacityReport>,
}
impl<A: SkillPanelAuthorization> super::panel_view::PanelSource for ReviewedSource<'_, A> {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, Error> {
        self.session
            .capture_with_skills(self.scope, self.access, self.turn, self.capacity, limit)
    }
    fn page(
        &mut self,
        snapshot: Hash,
        revision: u64,
        list: super::panel_view::List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, Error> {
        let current = self.session.current();
        if current.fingerprint() != snapshot || current.revision() != revision {
            return Err(Error::Stale);
        }
        validate_turn(self.session, self.scope, self.turn)?;
        match list {
            super::panel_view::List::Instructions => {
                self.session
                    .skill_panel_page(self.scope, self.access, self.turn, limit, cursor)
            }
            super::panel_view::List::Files => self.session.dashboard_page(
                self.scope,
                self.access,
                Filter::IncludedFiles,
                Sort::LedgerOrder,
                limit,
                cursor,
            ),
        }
    }
}
