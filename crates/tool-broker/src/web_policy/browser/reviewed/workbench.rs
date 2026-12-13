//! Revision-bound read-only host adapter. Each instance belongs to a single
//! UI-owned workspace; scope is checked, not authenticated here.
use super::{failure, receipt, search};
mod context;
mod tabs;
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
    snapshot_bytes: usize,
    tabs: tabs::Tabs,
}

impl Workbench {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            revision: 0,
            snapshot: None,
            context: context::Gate::new(),
            snapshot_bytes: 0,
            tabs: tabs::Tabs::new(),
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
        self.navigate_snapshot(Snapshot::remote_page(bytes, hash)?, bytes.len())
    }

    pub fn import_search(
        &mut self,
        scope: &Scope,
        revision: u64,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.navigate_snapshot(Snapshot::Search(search::parse(bytes, hash)?), bytes.len())
    }

    /// Close every tab and start a fresh empty tab. Approved ledger items
    /// already committed to the conversation are not browser history.
    pub fn close(&mut self, scope: &Scope, revision: u64) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.reset_tabs()
    }

    pub fn view(&self, scope: &Scope, revision: u64) -> io::Result<Value> {
        self.check(scope, revision)?;
        Ok(match &self.snapshot {
            None => json!({"schema":1,"type":"empty_browser_review","revision":revision}),
            Some(Snapshot::Search(search)) => {
                let mut value = search.view();
                value["revision"] = json!(revision);
                value
            }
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

    /// Frame for the isolated presentation process; no URL or host authority.
    pub fn preview_frame(&self, scope: &Scope, revision: u64, start: usize) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { panel, tab, .. }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        let page = panel.page(*tab, start, 32).map_err(|e| failure(e.code()))?;
        let frame = json!({
            "schema":1,"type":"inert_local_source","path":page.path,
            "kind":page.kind.label(),"total_lines":page.total_lines,
            "lines":page.lines.into_iter().map(|l|json!({
                "line":l.number,"text":l.text,"clipped":l.clipped
            })).collect::<Vec<_>>()
        });
        if serde_json::to_vec(&frame)?.len() > 262_000 {
            return Err(failure("preview frame too large"));
        }
        Ok(frame)
    }

    /// Only local files and host-owned loopback captures qualify for the
    /// restricted static renderer. Remote receipt HTML remains source-only.
    pub fn static_frame(&self, scope: &Scope, revision: u64) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { panel, origin, tab }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        let metadata = origin.metadata();
        if metadata["type"] != "imported_local_source"
            && metadata["type"] != "imported_loopback_source"
        {
            return Err(failure("remote receipt is source only"));
        }
        let path = metadata["path"]
            .as_str()
            .ok_or_else(|| failure("missing reviewed path"))?;
        let hash = metadata["document_sha256"]
            .as_str()
            .ok_or_else(|| failure("missing source digest"))?;
        let source = panel
            .static_source(*tab, path, super::sha(hash)?)
            .map_err(|e| failure(e.code()))?;
        let frame = json!({"schema":1,"type":"reviewed_static_html",
            "path":path,"sha256":hash,"source":source});
        if serde_json::to_vec(&frame)?.len() > 262_000 {
            return Err(failure("preview frame too large"));
        }
        Ok(frame)
    }

    /// Separate transport for a single reviewed HTML document staged inside
    /// an offline OS sandbox. Never pass this frame to the static renderer.
    pub fn isolated_html_frame(&self, scope: &Scope, revision: u64) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { panel, origin, tab }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        let metadata = origin.metadata();
        let kind = metadata["type"]
            .as_str()
            .ok_or_else(|| failure("missing origin"))?;
        match kind {
            "imported_local_source" | "imported_loopback_source" => {
                if metadata["render_kind"] != "code_source" {
                    return Err(failure("not reviewed HTML"));
                }
            }
            "imported_remote_receipt" => {
                if metadata["media"] != "text/html" {
                    return Err(failure("not reviewed HTML"));
                }
            }
            _ => return Err(failure("unsupported origin")),
        }
        let path = metadata["path"]
            .as_str()
            .ok_or_else(|| failure("missing reviewed path"))?;
        let hash = metadata["document_sha256"]
            .as_str()
            .ok_or_else(|| failure("missing source digest"))?;
        let source = panel
            .isolated_html_source(*tab, path, super::sha(hash)?)
            .map_err(|e| failure(e.code()))?;
        let frame = json!({"schema":1,"type":"reviewed_offline_html","revision":revision,
            "path":path,"sha256":hash,"source":source,"origin":metadata,
            "network_authorized":false,"host_execution_authorized":false});
        if serde_json::to_vec(&frame)?.len() > 512 * 1024 {
            return Err(failure("isolated HTML frame too large"));
        }
        Ok(frame)
    }

    /// Search the exact inert source, including local HTML, without evaluating it.
    pub fn find_source(&self, scope: &Scope, revision: u64, query: &str) -> io::Result<Value> {
        self.check(scope, revision)?;
        let Some(Snapshot::Page { panel, origin, tab }) = &self.snapshot else {
            return Err(failure("no reviewed page"));
        };
        let found = panel.find(*tab, query).map_err(|e| failure(e.code()))?;
        Ok(json!({
            "schema":1,"type":"reviewed_source_matches","trust":"untrusted_data",
            "origin":origin.metadata(),"revision":revision,
            "match_lines":found.lines,"more":found.more
        }))
    }

    /// Return original bytes with provenance, not clipped display lines.
    pub fn excerpt(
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
        let metadata = origin.metadata();
        let path = metadata["path"]
            .as_str()
            .ok_or_else(|| failure("missing reviewed path"))?;
        let hash = super::sha(
            metadata["document_sha256"]
                .as_str()
                .ok_or_else(|| failure("missing source digest"))?,
        )?;
        let excerpt = panel
            .excerpt(*tab, path, hash, start, count)
            .map_err(|e| failure(e.code()))?;
        use std::fmt::Write as _;
        let mut digest = String::with_capacity(64);
        for b in excerpt.excerpt_sha256 {
            let _ = write!(digest, "{b:02x}");
        }
        Ok(json!({
            "schema":1,"type":if metadata["type"] == "imported_local_source" {
                "imported_local_excerpt"
            } else if metadata["type"] == "imported_loopback_source" {
                "imported_loopback_excerpt"
            } else {
                "imported_remote_excerpt"
            },"trust":"untrusted_data","origin":metadata,
            "first_line":excerpt.first_line,"last_line":excerpt.last_line,
            "start_byte":excerpt.start_byte,"end_byte":excerpt.end_byte,
            "excerpt_sha256":digest,"text":excerpt.text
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
