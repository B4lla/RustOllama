//! Paged metadata projection for native UI. No tokenization or content
//! reads on paint. The host owns authentication and scope authorization.
use super::{Availability, Priority, Session, assembly::Occupancy};
use crate::{Category, Error, Hash, Scope, View};
use ai_domain::EvidenceId;
use std::collections::BTreeMap;

const MAX_PAGE: usize = 256;
const MAX_PAGE_SOURCE_IDS: usize = crate::MAX_ITEMS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Active,
    Archived,
    Category(Category),
    Files,
    Instructions,
    IncludedFiles,
    IncludedInstructions,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    LedgerOrder,
    LargestFirst,
    RecentFirst,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    instance: u64,
    snapshot: Hash,
    filter: Filter,
    sort: Sort,
    offset: usize,
}
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub category: Category,
    pub content: Hash,
    pub origin: EvidenceId,
    pub bytes: u64,
    pub availability: Availability,
    pub active: bool,
    pub pinned: bool,
    pub critical: bool,
    pub priority: Priority,
    pub last_used_turn: u64,
    /// Always non-additive, even for independently measured fragments.
    pub estimated_tokens: Option<u64>,
    pub source_ids: Vec<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CategoryCounts {
    pub active: usize,
    pub archived: usize,
    pub pinned: usize,
    pub stale: usize,
}
pub struct Panel {
    pub view: View,
    pub occupancy: Occupancy,
    pub categories: BTreeMap<Category, CategoryCounts>,
    pub can_undo: bool,
    pub event_count: usize,
}
pub struct Page {
    pub rows: Vec<Row>,
    pub total: usize,
    pub next: Option<Cursor>,
}
impl Session {
    /// Unknown stays unknown. The panel separates active/archived counts,
    /// estimated attribution and final measured prompt occupancy.
    pub fn panel(&self, scope: &Scope) -> Result<Panel, Error> {
        if scope != &self.ledger.scope {
            return Err(Error::Protected);
        }
        let active = self.active_set();
        let mut categories: BTreeMap<Category, CategoryCounts> = BTreeMap::new();
        for id in &self.order {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let entry = categories.entry(item.category).or_default();
            if active.contains(id) {
                entry.active += 1;
            } else {
                entry.archived += 1;
            }
            if item.pinned {
                entry.pinned += 1;
            }
            if self.stale(id)? {
                entry.stale += 1;
            }
        }
        Ok(Panel {
            view: self.view()?,
            occupancy: self.occupancy()?,
            categories,
            can_undo: self.undo.is_some(),
            event_count: self.events.len(),
        })
    }

    pub fn panel_page(
        &self,
        scope: &Scope,
        filter: Filter,
        sort: Sort,
        limit: usize,
        cursor: Option<Cursor>,
    ) -> Result<Page, Error> {
        if scope != &self.ledger.scope {
            return Err(Error::Protected);
        }
        if !(1..=MAX_PAGE).contains(&limit) {
            return Err(Error::Invalid);
        }
        let offset = match cursor {
            Some(c)
                if c.instance == self.instance
                    && c.snapshot == self.current().fingerprint()
                    && c.filter == filter
                    && c.sort == sort =>
            {
                c.offset
            }
            Some(_) => return Err(Error::Stale),
            None => 0,
        };
        let active = self.active_set();
        let ranked: BTreeMap<_, _> = self
            .rank(&[])?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        // Sort borrowed candidates, not fully cloned Rows. Large archived
        // summary source lists are copied only for the returned page.
        let mut candidates = Vec::new();
        for id in &self.order {
            let item = self.ledger.items.get(id).ok_or(Error::Missing)?;
            let is_active = active.contains(id);
            let include = match filter {
                Filter::All => true,
                Filter::Active => is_active,
                Filter::Archived => !is_active,
                Filter::Category(c) => item.category == c,
                Filter::Files => matches!(item.category, Category::File | Category::Attachment),
                Filter::Instructions => matches!(
                    item.category,
                    Category::System
                        | Category::Policy
                        | Category::ProjectInstructions
                        | Category::Skill
                ),
                Filter::IncludedFiles => {
                    is_active && matches!(item.category, Category::File | Category::Attachment)
                }
                Filter::IncludedInstructions => {
                    is_active
                        && matches!(
                            item.category,
                            Category::System
                                | Category::Policy
                                | Category::ProjectInstructions
                                | Category::Skill
                        )
                }
            };
            if !include {
                continue;
            }
            let rank = ranked.get(id).ok_or(Error::Missing)?;
            candidates.push((item, rank, is_active));
        }
        match sort {
            Sort::LedgerOrder => {}
            Sort::LargestFirst => candidates.sort_by(|a, b| {
                b.1.estimated_tokens
                    .cmp(&a.1.estimated_tokens)
                    .then_with(|| b.0.bytes.cmp(&a.0.bytes))
            }),
            Sort::RecentFirst => {
                candidates.sort_by(|a, b| b.1.last_used_turn.cmp(&a.1.last_used_turn))
            }
        }
        let total = candidates.len();
        if offset > total {
            return Err(Error::Stale);
        }
        let mut rows = Vec::with_capacity(limit.min(total - offset));
        let mut source_ids = 0usize;
        for (item, rank, is_active) in candidates.into_iter().skip(offset).take(limit) {
            let next = source_ids
                .checked_add(item.sources.len())
                .ok_or(Error::Overflow)?;
            if next > MAX_PAGE_SOURCE_IDS {
                if rows.is_empty() {
                    return Err(Error::Capacity);
                }
                break;
            }
            source_ids = next;
            rows.push(Row {
                id: item.id.clone(),
                category: item.category,
                content: item.content,
                origin: item.origin.clone(),
                bytes: item.bytes,
                availability: rank.availability,
                active: is_active,
                pinned: item.pinned,
                critical: item.critical,
                priority: rank.priority,
                last_used_turn: rank.last_used_turn,
                estimated_tokens: rank.estimated_tokens,
                source_ids: item.sources.clone(),
            });
        }
        let end = offset.checked_add(rows.len()).ok_or(Error::Overflow)?;
        let next = (end < total).then_some(Cursor {
            instance: self.instance,
            snapshot: self.current().fingerprint(),
            filter,
            sort,
            offset: end,
        });
        Ok(Page { rows, total, next })
    }
}
