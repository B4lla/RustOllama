//! Toolkit-neutral controller for the native context inspector. The host
//! owns the authenticated session and the lifetime of every metadata grant.
//! No I/O on paint, no raw prompt, no inferred permissions, no fake counts.
use super::durable::DurableSession;
use super::{
    Session,
    dashboard::{
        CONTRACT_VERSION, CapacityReport, Header, IncludedCapture, Page, PageResult, PanelAccess,
    },
    panel::{Cursor, Filter, Sort},
};
use crate::{Error, Hash, MAX_ITEMS, Receipt, Scope};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

pub mod presentation;

pub const PAGE_SIZE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Files,
    Instructions,
}
impl List {
    fn filter(self) -> Filter {
        match self {
            Self::Files => Filter::IncludedFiles,
            Self::Instructions => Filter::IncludedInstructions,
        }
    }
    fn accepts(self, category: &str) -> bool {
        match self {
            Self::Files => matches!(category, "file" | "attachment"),
            Self::Instructions => matches!(
                category,
                "system" | "policy" | "project_instructions" | "skill"
            ),
        }
    }
}

/// In-process, authenticated host boundary. Implementations reauthorize
/// every read and keep their scope fixed. For F10, use capture_with_skills
/// and skill_panel_page for instruction pages. Never send Cursor over IPC.
pub trait PanelSource {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, Error>;
    fn page(
        &mut self,
        snapshot: Hash,
        revision: u64,
        list: List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, Error>;
}

/// Mount point for a workbench's currently authorized chat. Dropping the
/// source also drops its cached grants/cursor state. No source is an
/// explicit unavailable state, never an empty synthetic context.
#[derive(Default)]
pub struct WorkbenchSource {
    source: Option<Box<dyn PanelSource>>,
}
impl WorkbenchSource {
    pub fn attached(source: impl PanelSource + 'static) -> Self {
        Self {
            source: Some(Box::new(source)),
        }
    }
    pub fn is_attached(&self) -> bool {
        self.source.is_some()
    }
}
impl PanelSource for WorkbenchSource {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, Error> {
        self.source.as_mut().ok_or(Error::Missing)?.capture(limit)
    }
    fn page(
        &mut self,
        snapshot: Hash,
        revision: u64,
        list: List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, Error> {
        self.source
            .as_mut()
            .ok_or(Error::Missing)?
            .page(snapshot, revision, list, cursor, limit)
    }
}

/// Direct read-only source for an already authorized host Session. A live
/// durable host can implement PanelSource itself while retaining ownership.
/// This adapter does not create grants, open files or make runtime requests.
pub struct SessionSource<A> {
    session: Session,
    scope: Scope,
    access: A,
    capacity: Option<CapacityReport>,
    captured_instance: Option<u64>,
}
impl<A: PanelAccess> SessionSource<A> {
    pub fn new(
        session: Session,
        scope: Scope,
        access: A,
        capacity: Option<CapacityReport>,
    ) -> Self {
        Self {
            session,
            scope,
            access,
            capacity,
            captured_instance: None,
        }
    }
    pub fn replace_session(&mut self, session: Session, capacity: Option<CapacityReport>) {
        self.session = session;
        self.capacity = capacity;
        self.captured_instance = None;
    }
}
impl<A: PanelAccess> PanelSource for SessionSource<A> {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, Error> {
        self.captured_instance = None;
        let capture = self.session.capture_included(
            &self.scope,
            &mut self.access,
            self.capacity.as_ref(),
            limit,
        )?;
        self.captured_instance = Some(self.session.instance());
        Ok(capture)
    }
    fn page(
        &mut self,
        snapshot: Hash,
        revision: u64,
        list: List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, Error> {
        let current = self.session.current();
        if self.captured_instance != Some(self.session.instance())
            || current.fingerprint() != snapshot
            || current.revision() != revision
        {
            return Err(Error::Stale);
        }
        self.session.dashboard_page(
            &self.scope,
            &mut self.access,
            list.filter(),
            Sort::LedgerOrder,
            limit,
            cursor,
        )
    }
}

/// In-process adapter for a native workbench that already owns a durable
/// conversation. The controller borrows the authoritative session only for
/// an explicit refresh/page request; no second mutable session or ledger
/// is created. The UI must invalidate on host scope/lease changes.
/// A failed CAS or conflicting borrow hides the entire panel.
pub struct DurableSource<A> {
    session: Rc<RefCell<DurableSession>>,
    scope: Scope,
    access: A,
    capacity: Rc<RefCell<Option<CapacityReport>>>,
    captured: Option<DurableCapture>,
}
struct DurableCapture {
    instance: u64,
    receipt: Option<Receipt>,
    capacity: Option<CapacityReport>,
}
fn same_receipt(previous: Option<&Receipt>, current: Option<&Receipt>) -> bool {
    match (previous, current) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.snapshot == b.snapshot
                && a.serialized_prompt == b.serialized_prompt
                && a.total == b.total
        }
        _ => false,
    }
}
impl<A: PanelAccess> DurableSource<A> {
    pub fn new(
        session: Rc<RefCell<DurableSession>>,
        scope: Scope,
        access: A,
        capacity: Rc<RefCell<Option<CapacityReport>>>,
    ) -> Self {
        Self {
            session,
            scope,
            access,
            capacity,
            captured: None,
        }
    }
}
impl<A: PanelAccess> PanelSource for DurableSource<A> {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, Error> {
        self.captured = None;
        let durable = self.session.try_borrow().map_err(|_| Error::Busy)?;
        let session = durable.session()?;
        let capacity = self.capacity.try_borrow().map_err(|_| Error::Busy)?;
        let capture =
            session.capture_included(&self.scope, &mut self.access, capacity.as_ref(), limit)?;
        self.captured = Some(DurableCapture {
            instance: session.instance(),
            receipt: session.ledger.receipt.clone(),
            capacity: capacity.as_ref().cloned(),
        });
        Ok(capture)
    }
    fn page(
        &mut self,
        snapshot: Hash,
        revision: u64,
        list: List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, Error> {
        let durable = self.session.try_borrow().map_err(|_| Error::Busy)?;
        let session = durable.session()?;
        let current = session.current();
        let capacity = self.capacity.try_borrow().map_err(|_| Error::Busy)?;
        let captured = self.captured.as_ref().ok_or(Error::Stale)?;
        // A measured count or live capacity report can change without a
        // new ledger revision. Do not mix the old header with new rows.
        if captured.instance != session.instance()
            || current.fingerprint() != snapshot
            || current.revision() != revision
            || captured.capacity.as_ref() != capacity.as_ref()
            || !same_receipt(captured.receipt.as_ref(), session.ledger.receipt.as_ref())
        {
            return Err(Error::Stale);
        }
        session.dashboard_page(
            &self.scope,
            &mut self.access,
            list.filter(),
            Sort::LedgerOrder,
            limit,
            cursor,
        )
    }
}

struct Paged {
    current: PageResult,
    start: usize,
    cursor: Option<Cursor>,
    previous: Vec<(usize, Option<Cursor>)>,
}
struct Visible {
    header: Header,
    files: Paged,
    instructions: Paged,
}
impl Visible {
    fn list(&self, list: List) -> &Paged {
        match list {
            List::Files => &self.files,
            List::Instructions => &self.instructions,
        }
    }
    fn list_mut(&mut self, list: List) -> &mut Paged {
        match list {
            List::Files => &mut self.files,
            List::Instructions => &mut self.instructions,
        }
    }
}
#[derive(Default)]
pub struct PanelModel {
    visible: Option<Visible>,
    error: Option<Error>,
}
fn validate_page(
    header: &Header,
    list: List,
    result: &PageResult,
    start: usize,
) -> Result<(), Error> {
    let page = &result.page;
    let end = start
        .checked_add(page.entries.len())
        .ok_or(Error::Overflow)?;
    if header.version != CONTRACT_VERSION
        || page.version != CONTRACT_VERSION
        || header.snapshot != page.snapshot
        || header.revision != page.revision
    {
        return Err(Error::Stale);
    }
    if page.total > MAX_ITEMS
        || page.entries.len() > PAGE_SIZE
        || end > page.total
        || page.has_more != result.next.is_some()
        || page.has_more != (end < page.total)
        || (page.entries.is_empty() && page.total != 0)
    {
        return Err(Error::Invalid);
    }
    let mut ids = BTreeSet::new();
    if page
        .entries
        .iter()
        .any(|entry| !entry.active || !list.accepts(entry.category) || !ids.insert(&entry.id))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
impl PanelModel {
    pub fn header(&self) -> Option<&Header> {
        self.visible.as_ref().map(|v| &v.header)
    }
    pub fn page(&self, list: List) -> Option<&Page> {
        self.visible.as_ref().map(|v| &v.list(list).current.page)
    }
    pub fn range(&self, list: List) -> Option<(usize, usize, usize)> {
        let p = self.visible.as_ref()?.list(list);
        Some((
            if p.current.page.total == 0 {
                0
            } else {
                p.start + 1
            },
            p.start + p.current.page.entries.len(),
            p.current.page.total,
        ))
    }
    pub fn has_previous(&self, list: List) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|v| !v.list(list).previous.is_empty())
    }
    pub fn has_next(&self, list: List) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|v| v.list(list).current.next.is_some())
    }
    pub fn error(&self) -> Option<Error> {
        self.error
    }
    /// The host calls this synchronously on logout, scope change, revocation
    /// or before replacing the underlying session. Cached rows are removed.
    pub fn invalidate(&mut self) {
        self.visible = None;
        self.error = None;
    }
    fn fail(&mut self, error: Error) -> Error {
        self.visible = None;
        self.error = Some(error);
        error
    }
    /// Atomically invalidate the old view before attaching the new chat.
    /// No metadata from a previous scope survives a failed refresh.
    pub fn switch_source(
        &mut self,
        slot: &mut WorkbenchSource,
        next: WorkbenchSource,
    ) -> Result<(), Error> {
        self.invalidate();
        *slot = next;
        if slot.is_attached() {
            self.refresh(slot)
        } else {
            Ok(())
        }
    }
    pub fn refresh(&mut self, source: &mut impl PanelSource) -> Result<(), Error> {
        self.invalidate();
        let capture = source.capture(PAGE_SIZE).map_err(|e| self.fail(e))?;
        validate_page(&capture.header, List::Files, &capture.files, 0).map_err(|e| self.fail(e))?;
        validate_page(
            &capture.header,
            List::Instructions,
            &capture.instructions,
            0,
        )
        .map_err(|e| self.fail(e))?;
        let initial = |current| Paged {
            current,
            start: 0,
            cursor: None,
            previous: Vec::new(),
        };
        self.visible = Some(Visible {
            header: capture.header,
            files: initial(capture.files),
            instructions: initial(capture.instructions),
        });
        Ok(())
    }
    pub fn move_page(
        &mut self,
        source: &mut impl PanelSource,
        list: List,
        forward: bool,
    ) -> Result<bool, Error> {
        let Some(v) = self.visible.as_ref() else {
            return Ok(false);
        };
        let p = v.list(list);
        let (start, cursor) = if forward {
            let Some(cursor) = p.current.next else {
                return Ok(false);
            };
            (
                p.start
                    .checked_add(p.current.page.entries.len())
                    .ok_or(Error::Overflow)?,
                Some(cursor),
            )
        } else {
            let Some(&previous) = p.previous.last() else {
                return Ok(false);
            };
            previous
        };
        let total = p.current.page.total;
        let result = source
            .page(
                v.header.snapshot,
                v.header.revision,
                list,
                cursor,
                PAGE_SIZE,
            )
            .map_err(|e| self.fail(e))?;
        let Some(v) = self.visible.as_ref() else {
            return Err(Error::Stale);
        };
        if let Err(e) = validate_page(&v.header, list, &result, start) {
            return Err(self.fail(e));
        }
        if result.page.total != total {
            return Err(self.fail(Error::Stale));
        }
        let Some(v) = self.visible.as_mut() else {
            return Err(Error::Stale);
        };
        let p = v.list_mut(list);
        if forward {
            p.previous.push((p.start, p.cursor));
        } else {
            let _ = p.previous.pop();
        }
        p.start = start;
        p.cursor = cursor;
        p.current = result;
        Ok(true)
    }
}
