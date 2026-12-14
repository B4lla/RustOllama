//! Bounded, revision-bound history for the toolkit-neutral reviewed workbench.
//! No network, file I/O, active HTML, or provider authorization is performed here.
use super::{Snapshot, Workbench, failure, receipt, search};
use crate::Scope;
use crate::web_policy::browser::local_view::RenderKind;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;

pub const MAX_WORKBENCH_TABS: usize = 8;
pub const MAX_TAB_HISTORY: usize = 8;
pub const MAX_HISTORY_RECEIPT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
struct Slot {
    snapshot: Option<Snapshot>,
    bytes: usize,
}

#[derive(Default)]
struct Tab {
    // The active tab's current slot is held by Workbench itself.
    current: Slot,
    past: Vec<Slot>,
    future: Vec<Slot>,
}

pub(super) struct Tabs {
    active: u64,
    next: u64,
    entries: BTreeMap<u64, Tab>,
}

impl Tabs {
    pub(super) fn new() -> Self {
        Self {
            active: 1,
            next: 1,
            entries: BTreeMap::from([(1, Tab::default())]),
        }
    }

    fn next_id(&self) -> io::Result<u64> {
        self.next
            .checked_add(1)
            .ok_or_else(|| failure("browser tab ids exhausted"))
    }

    fn charged(&self) -> usize {
        self.entries
            .values()
            .map(|tab| {
                tab.current.bytes
                    + tab.past.iter().map(|s| s.bytes).sum::<usize>()
                    + tab.future.iter().map(|s| s.bytes).sum::<usize>()
            })
            .sum()
    }
}

impl Snapshot {
    pub(super) fn remote_page(bytes: &[u8], hash: &str) -> io::Result<Self> {
        let (panel, origin) = receipt::parse(bytes, hash)?;
        Self::from_page(panel, origin)
    }

    fn from_page(
        mut panel: crate::web_policy::browser::local_view::Panel,
        origin: receipt::Origin,
    ) -> io::Result<Self> {
        let path = origin.metadata()["path"]
            .as_str()
            .ok_or_else(|| failure("missing reviewed path"))?;
        let tab = panel.open(path).map_err(|e| failure(e.code()))?;
        Ok(Self::Page { panel, origin, tab })
    }

    fn local_page(path: &str, kind: RenderKind, bytes: &[u8], hash: &str) -> io::Result<Self> {
        let (panel, origin) = receipt::local_source(path, kind, bytes, hash)?;
        Self::from_page(panel, origin)
    }

    fn identity(&self) -> Value {
        match self {
            Self::Page { origin, .. } => {
                let m = origin.metadata();
                if m["type"] == "imported_local_source" {
                    json!({"kind":"local","path":m["path"],"render_kind":m["render_kind"]})
                } else if m["type"] == "imported_loopback_source" {
                    json!({"kind":"loopback","url":m["url"],"path":m["path"],
                        "render_kind":m["render_kind"],"pid":m["pid"],
                        "started_utc_ticks":m["started_utc_ticks"]})
                } else {
                    json!({"kind":"remote","url":m["url"],"media":m["media"]})
                }
            }
            Self::Search(result) => {
                let v = result.view();
                json!({"kind":"search","endpoint":v["origin"]["endpoint"],"query":v["origin"]["query"],"url":v["origin"]["url"]})
            }
        }
    }
}

impl Workbench {
    fn take_current(&mut self) -> Slot {
        Slot {
            snapshot: self.snapshot.take(),
            bytes: std::mem::take(&mut self.snapshot_bytes),
        }
    }

    fn set_current(&mut self, slot: Slot) {
        self.snapshot = slot.snapshot;
        self.snapshot_bytes = slot.bytes;
    }

    fn finish_navigation(&mut self, next: u64) -> u64 {
        // Every tab/history mutation invalidates pending context approval,
        // including a return to the exact same receipt.
        self.context.cancel();
        self.revision = next;
        next
    }

    fn budget(&self, retained: usize, added: usize) -> io::Result<()> {
        if retained
            .checked_add(added)
            .is_none_or(|n| n > MAX_HISTORY_RECEIPT_BYTES)
        {
            return Err(failure("browser history receipt budget exceeded"));
        }
        Ok(())
    }

    pub(super) fn navigate_snapshot(
        &mut self,
        snapshot: Snapshot,
        bytes: usize,
    ) -> io::Result<u64> {
        let next = self.next()?;
        let tab = self
            .tabs
            .entries
            .get(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?;
        let old_charge = self.tabs.charged() + self.snapshot_bytes;
        let discarded: usize = tab.future.iter().map(|s| s.bytes).sum();
        let evicted = if self.snapshot.is_some() && tab.past.len() == MAX_TAB_HISTORY - 1 {
            tab.past.first().map_or(0, |s| s.bytes)
        } else {
            0
        };
        self.budget(old_charge - discarded - evicted, bytes)?;
        let previous = self.take_current();
        let tab = self
            .tabs
            .entries
            .get_mut(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?;
        tab.future.clear();
        if previous.snapshot.is_some() {
            if tab.past.len() == MAX_TAB_HISTORY - 1 {
                tab.past.remove(0);
            }
            tab.past.push(previous);
        }
        self.set_current(Slot {
            snapshot: Some(snapshot),
            bytes,
        });
        Ok(self.finish_navigation(next))
    }

    fn reload_snapshot(&mut self, snapshot: Snapshot, bytes: usize) -> io::Result<u64> {
        let next = self.next()?;
        let current = self
            .snapshot
            .as_ref()
            .ok_or_else(|| failure("no reviewed page to reload"))?;
        if current.identity() != snapshot.identity() {
            return Err(failure("reload source identity changed"));
        }
        self.budget(self.tabs.charged(), bytes)?;
        self.set_current(Slot {
            snapshot: Some(snapshot),
            bytes,
        });
        Ok(self.finish_navigation(next))
    }

    pub(super) fn reset_tabs(&mut self) -> io::Result<u64> {
        let revision = self.next()?;
        let id = self.tabs.next_id()?;
        self.tabs.entries.clear();
        self.tabs.entries.insert(id, Tab::default());
        self.tabs.active = id;
        self.tabs.next = id;
        self.set_current(Slot::default());
        Ok(self.finish_navigation(revision))
    }

    pub fn tabs_view(&self, scope: &Scope, revision: u64) -> io::Result<Value> {
        self.check(scope, revision)?;
        let tabs: Vec<_> = self
            .tabs
            .entries
            .iter()
            .map(|(id, tab)| {
                let active = *id == self.tabs.active;
                let snapshot = if active {
                    self.snapshot.as_ref()
                } else {
                    tab.current.snapshot.as_ref()
                };
                json!({
                    "id":id,"active":active,"can_back":!tab.past.is_empty(),
                    "can_forward":!tab.future.is_empty(),
                    "source":snapshot.map(Snapshot::identity)
                })
            })
            .collect();
        Ok(json!({
            "schema":1,"type":"reviewed_browser_tabs","revision":revision,
            "active_tab":self.tabs.active,"tabs":tabs,
            "receipt_bytes":self.tabs.charged()+self.snapshot_bytes,
            "receipt_limit":MAX_HISTORY_RECEIPT_BYTES,
            "view":self.view(scope,revision)?
        }))
    }

    pub fn open_tab(&mut self, scope: &Scope, revision: u64) -> io::Result<u64> {
        self.check(scope, revision)?;
        if self.tabs.entries.len() >= MAX_WORKBENCH_TABS {
            return Err(failure("browser tab limit reached"));
        }
        let next = self.next()?;
        let id = self.tabs.next_id()?;
        let current = self.take_current();
        let old = self
            .tabs
            .entries
            .get_mut(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?;
        old.current = current;
        self.tabs.entries.insert(id, Tab::default());
        self.tabs.active = id;
        self.tabs.next = id;
        Ok(self.finish_navigation(next))
    }

    pub fn select_tab(&mut self, scope: &Scope, revision: u64, id: u64) -> io::Result<u64> {
        self.check(scope, revision)?;
        if id == self.tabs.active {
            return Ok(revision);
        }
        if !self.tabs.entries.contains_key(&id) {
            return Err(failure("unknown browser tab"));
        }
        let next = self.next()?;
        let current = self.take_current();
        self.tabs
            .entries
            .get_mut(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?
            .current = current;
        let selected = std::mem::take(
            &mut self
                .tabs
                .entries
                .get_mut(&id)
                .ok_or_else(|| failure("unknown browser tab"))?
                .current,
        );
        self.tabs.active = id;
        self.set_current(selected);
        Ok(self.finish_navigation(next))
    }

    pub fn close_tab(&mut self, scope: &Scope, revision: u64, id: u64) -> io::Result<u64> {
        self.check(scope, revision)?;
        if !self.tabs.entries.contains_key(&id) {
            return Err(failure("unknown browser tab"));
        }
        if self.tabs.entries.len() == 1 {
            return self.reset_tabs();
        }
        let next = self.next()?;
        self.tabs.entries.remove(&id);
        if id == self.tabs.active {
            let (selected, slot) = {
                let (&selected, tab) = self
                    .tabs
                    .entries
                    .iter_mut()
                    .next()
                    .ok_or_else(|| failure("missing remaining browser tab"))?;
                (selected, std::mem::take(&mut tab.current))
            };
            self.tabs.active = selected;
            self.set_current(slot);
        }
        Ok(self.finish_navigation(next))
    }

    pub fn back(&mut self, scope: &Scope, revision: u64) -> io::Result<u64> {
        self.history_step(scope, revision, false)
    }

    pub fn forward(&mut self, scope: &Scope, revision: u64) -> io::Result<u64> {
        self.history_step(scope, revision, true)
    }

    fn history_step(&mut self, scope: &Scope, revision: u64, forward: bool) -> io::Result<u64> {
        self.check(scope, revision)?;
        let next = self.next()?;
        let tab = self
            .tabs
            .entries
            .get(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?;
        if (forward && tab.future.is_empty()) || (!forward && tab.past.is_empty()) {
            return Err(failure("browser history boundary"));
        }
        let current = self.take_current();
        let tab = self
            .tabs
            .entries
            .get_mut(&self.tabs.active)
            .ok_or_else(|| failure("missing active browser tab"))?;
        let selected = if forward {
            tab.past.push(current);
            tab.future.pop()
        } else {
            tab.future.push(current);
            tab.past.pop()
        }
        .ok_or_else(|| failure("browser history boundary"))?;
        self.set_current(selected);
        Ok(self.finish_navigation(next))
    }

    /// Select a result and import its separately obtained reviewed receipt.
    /// Exact URL equality; never grants permission to fetch it.
    pub fn open_result_page(
        &mut self,
        scope: &Scope,
        revision: u64,
        index: usize,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        let selection = self.select_result(scope, revision, index)?;
        let snapshot = Snapshot::remote_page(bytes, hash)?;
        if snapshot.identity()["url"] != selection["result"]["url"] {
            return Err(failure("page does not match selected search result"));
        }
        self.navigate_snapshot(snapshot, bytes.len())
    }

    pub fn reload_page(
        &mut self,
        scope: &Scope,
        revision: u64,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.reload_snapshot(Snapshot::remote_page(bytes, hash)?, bytes.len())
    }

    pub fn reload_search(
        &mut self,
        scope: &Scope,
        revision: u64,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.reload_snapshot(Snapshot::Search(search::parse(bytes, hash)?), bytes.len())
    }

    pub fn import_local(
        &mut self,
        scope: &Scope,
        revision: u64,
        path: &str,
        kind: RenderKind,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.navigate_snapshot(Snapshot::local_page(path, kind, bytes, hash)?, bytes.len())
    }

    /// Import a bounded capture from the trusted host. No socket I/O here.
    pub fn import_loopback(
        &mut self,
        scope: &Scope,
        revision: u64,
        panel: crate::web_policy::browser::local_view::Panel,
        port: u16,
        pid: u32,
        started: u64,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        let (panel, origin, bytes) = receipt::loopback_source(panel, port, pid, started)?;
        self.navigate_snapshot(Snapshot::from_page(panel, origin)?, bytes)
    }

    pub fn reload_loopback(
        &mut self,
        scope: &Scope,
        revision: u64,
        panel: crate::web_policy::browser::local_view::Panel,
        port: u16,
        pid: u32,
        started: u64,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        let (panel, origin, bytes) = receipt::loopback_source(panel, port, pid, started)?;
        self.reload_snapshot(Snapshot::from_page(panel, origin)?, bytes)
    }

    pub fn reload_local(
        &mut self,
        scope: &Scope,
        revision: u64,
        path: &str,
        kind: RenderKind,
        bytes: &[u8],
        hash: &str,
    ) -> io::Result<u64> {
        self.check(scope, revision)?;
        self.reload_snapshot(Snapshot::local_page(path, kind, bytes, hash)?, bytes.len())
    }
}
