//! Revision-bound read-only host adapter. Each instance belongs to a single
//! UI-owned workspace; scope is checked, not authenticated here.
use super::{failure, receipt, search};
mod context;
pub mod ledger;
use crate::Scope;
use crate::web_policy::browser::local_view::Panel;
pub use context::{ContextIntent, ContextSelection};
use serde_json::{Value, json};
use std::io;

enum Snapshot {
    Page {
        panel: Panel,
        origin: receipt::Origin,
        tab: u64,
    },
    Search(search::ReviewedSearch),
}

pub struct Workbench {
    scope: Scope,
    revision: u64,
    snapshot: Option<Snapshot>,
    context: context::Gate,
}

impl Workbench {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            revision: 0,
            snapshot: None,
            context: context::Gate::new(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn check(&self, scope: &Scope, revision: u64) -> io::Result<()> {
        if scope != &self.scope || revision != self.revision {
            return Err(failure("stale or foreign browser review"));
        }
        Ok(())
    }

    fn next(&self) -> io::Result<u64> {
        self.revision
            .checked_add(1)
            .ok_or_else(|| failure("browser revision exhausted"))
    }

    /// The caller obtains the bytes after explicit local file selection.
    /// A failed import keeps the previous snapshot and revision unchanged.
    pub fn import_page(
        &mut self,
        scope: &Scope,
        revision: u64,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        let next = self.next()?;
        let (mut panel, origin) = receipt::parse(bytes, hash)?;
        let path = origin.metadata()["path"]
            .as_str()
            .ok_or_else(|| failure("missing reviewed path"))?;
        let tab = panel.open(path).map_err(|e| failure(e.code()))?;
        self.snapshot = Some(Snapshot::Page { panel, origin, tab });
        self.context.cancel();
        self.revision = next;
        Ok(next)
    }

    pub fn import_search(
        &mut self,
        scope: &Scope,
        revision: u64,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        let next = self.next()?;
        let reviewed = search::parse(bytes, hash)?;
        self.snapshot = Some(Snapshot::Search(reviewed));
        self.context.cancel();
        self.revision = next;
        Ok(next)
    }

    pub fn close(&mut self, scope: &Scope, revision: u64) -> io::Result<u64> {
        self.check(scope, revision)?;
        let next = self.next()?;
        self.snapshot = None;
        self.context.cancel();
        self.revision = next;
        Ok(next)
    }

    pub fn view(&self, scope: &Scope, revision: u64) -> io::Result<Value> {
        self.check(scope, revision)?;
        Ok(match &self.snapshot {
            None => json!({"schema":1,"type":"empty_browser_review","revision":revision}),
            Some(Snapshot::Search(search)) => search.view(),
            Some(Snapshot::Page { origin, .. }) => json!({
                "schema":1,"type":"imported_page_review","trust":"untrusted_data",
                "origin":origin.metadata(),"revision":revision
            }),
        })
    }

    pub fn page(
        &self,
        scope: &Scope,
        revision: u64,
        start: usize,
        count: usize,
    ) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { panel, origin, tab }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        let page = panel
            .page(*tab, start, count)
            .map_err(|e| failure(e.code()))?;
        Ok(json!({
            "schema":1,"type":"reviewed_page_lines","trust":"untrusted_data",
            "origin":origin.metadata(),"revision":revision,"total_lines":page.total_lines,
            "lines":page.lines.into_iter().map(|l|json!({"line":l.number,"text":l.text,"clipped":l.clipped})).collect::<Vec<_>>()
        }))
    }

    pub fn fragments(&self, scope: &Scope, revision: u64, query: &str) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { origin, .. }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        origin.matches(query).map_err(failure)
    }

    pub fn fragment(&self, scope: &Scope, revision: u64, index: usize) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { origin, .. }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        origin.fragment(index).map_err(failure)
    }

    pub fn select_result(&self, scope: &Scope, revision: u64, index: usize) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Search(search)) = &self.snapshot else {
            return Err(failure("no reviewed search"));
        };
        search.select(index)
    }
}
