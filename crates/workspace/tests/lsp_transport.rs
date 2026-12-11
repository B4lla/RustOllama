#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{EditorLsp, Error, LspReply, LspState, LspTransport, ProjectSessions, Result};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::VecDeque, fs, path::PathBuf, rc::Rc, time::Duration};

#[derive(Default)]
struct Shared {
    sent: Vec<Value>,
    incoming: VecDeque<Value>,
    fail_send: bool,
    aborted: bool,
}
#[derive(Clone, Default)]
struct Wire(Rc<RefCell<Shared>>);
impl LspTransport for Wire {
    fn send(&mut self, v: &Value, _: Duration) -> Result<()> {
        let mut s = self.0.borrow_mut();
        if s.fail_send {
            return Err(Error::Conflict);
        }
        s.sent.push(v.clone());
        Ok(())
    }
    fn receive(&mut self, _: Duration) -> Result<Option<Value>> {
        Ok(self.0.borrow_mut().incoming.pop_front())
    }
    fn abort(&mut self) {
        self.0.borrow_mut().aborted = true;
    }
}
impl Wire {
    fn push(&self, v: Value) {
        self.0.borrow_mut().incoming.push_back(v);
    }
    fn last(&self) -> Value {
        self.0.borrow().sent.last().unwrap().clone()
    }
}
struct Fixture {
    _d: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        let root = p.join("project space");
        let control = p.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        fs::write(root.join("a #.rs"), "a😀").unwrap();
        Self {
            _d: d,
            root,
            control,
        }
    }
    fn open(&self) -> ProjectSessions {
        let mut s = ProjectSessions::default();
        s.open_folder("p", &self.root, &self.control).unwrap();
        s.project_mut("p").unwrap().open_buffer("a #.rs").unwrap();
        s
    }
}
fn start(s: &ProjectSessions, w: &Wire) -> EditorLsp<Wire> {
    let p = s.project("p").unwrap();
    let mut c = EditorLsp::start(p, w.clone(), Duration::from_secs(1)).unwrap();
    let id = w.last()["id"].clone();
    w.push(json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{
        "textDocumentSync":1,"hoverProvider":true,"completionProvider":{}}}}));
    assert_eq!(c.poll(p).unwrap(), Some(LspReply::Initialized));
    assert_eq!(w.last()["method"], "initialized");
    c
}
#[test]
fn sync_and_query_exact_buffer_uri_and_utf16() {
    let f = Fixture::new();
    let s = f.open();
    let p = s.project("p").unwrap();
    let w = Wire::default();
    let mut c = start(&s, &w);
    c.sync_buffer(p, "a #.rs").unwrap();
    let msg = w.last();
    let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/project%20space/a%20%23.rs"));
    let id = c.query(p, "a #.rs", "textDocument/hover", 5).unwrap();
    assert_eq!(w.last()["params"]["position"]["character"], 3);
    w.push(json!({"jsonrpc":"2.0","id":id,"result":null}));
    assert!(matches!(c.poll(p).unwrap(), Some(LspReply::Result { .. })));
    c.close_buffer(p, "a #.rs").unwrap();
    c.shutdown().unwrap();
    let id = w.last()["id"].clone();
    w.push(json!({"jsonrpc":"2.0","id":id,"result":null}));
    assert_eq!(c.poll(p).unwrap(), Some(LspReply::Shutdown));
    assert_eq!(w.last()["method"], "exit");
}
#[test]
fn unsynced_buffer_invalidates_response_and_query() {
    let f = Fixture::new();
    let mut s = f.open();
    let w = Wire::default();
    let mut c = start(&s, &w);
    let p = s.project_mut("p").unwrap();
    c.sync_buffer(p, "a #.rs").unwrap();
    let id = c.query(p, "a #.rs", "textDocument/hover", 0).unwrap();
    let b = p.buffer_view("a #.rs").unwrap();
    p.edit("a #.rs", &b.text_sha256, "local".into()).unwrap();
    assert!(c.query(p, "a #.rs", "textDocument/hover", 0).is_err());
    w.push(json!({"jsonrpc":"2.0","id":id,"result":null}));
    assert_eq!(c.poll(p).unwrap(), Some(LspReply::Stale { id }));
    c.sync_buffer(p, "a #.rs").unwrap();
    assert_eq!(w.last()["method"], "textDocument/didChange");
}
#[test]
fn rejects_cross_root_and_unknown_buffer() {
    let f = Fixture::new();
    let g = Fixture::new();
    let s = f.open();
    let other = g.open();
    let w = Wire::default();
    let mut c = start(&s, &w);
    assert!(
        c.sync_buffer(other.project("p").unwrap(), "a #.rs")
            .is_err()
    );
    assert!(c.sync_buffer(s.project("p").unwrap(), "../x").is_err());
}
#[test]
fn rejects_server_edits_without_mutating_source() {
    let f = Fixture::new();
    let s = f.open();
    let p = s.project("p").unwrap();
    let w = Wire::default();
    let mut c = start(&s, &w);
    w.push(json!({"jsonrpc":"2.0","id":"server","method":"workspace/applyEdit","params":{}}));
    assert!(matches!(
        c.poll(p).unwrap(),
        Some(LspReply::RejectServerRequest { .. })
    ));
    assert_eq!(w.last()["error"]["code"], -32601);
    assert_eq!(fs::read_to_string(f.root.join("a #.rs")).unwrap(), "a😀");
}
#[test]
fn timeout_poll_and_transport_failure_are_distinct() {
    let f = Fixture::new();
    let s = f.open();
    let p = s.project("p").unwrap();
    let w = Wire::default();
    let mut c = start(&s, &w);
    assert_eq!(c.poll(p).unwrap(), None);
    assert_eq!(c.state(), LspState::Ready);
    w.0.borrow_mut().fail_send = true;
    assert!(c.sync_buffer(p, "a #.rs").is_err());
    assert_eq!(c.state(), LspState::Failed);
    assert!(w.0.borrow().aborted);
}
