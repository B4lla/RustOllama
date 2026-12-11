#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{BufferStatus, ProjectSessions, WatchWake};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(d.path()).unwrap();
        let root = base.join("root");
        let control = base.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        fs::write(root.join("a"), "base").unwrap();
        Self {
            _dir: d,
            root,
            control,
        }
    }
    fn open(&self, s: &mut ProjectSessions, id: &str) {
        s.open_folder(id, &self.root, &self.control).unwrap();
    }
}

const DELAY: Duration = Duration::from_millis(200);

#[test]
fn burst_from_callback_thread_coalesces_to_one_wake_and_scan() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let signal = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    assert_eq!(s.poll_due(t, 1).unwrap().len(), 1);
    fs::write(f.root.join("a"), "changed").unwrap();
    thread::spawn(move || {
        for _ in 0..10_000 {
            signal.notify(false).unwrap();
        }
    })
    .join()
    .unwrap();
    assert!(wake.wait_timeout(Duration::ZERO).unwrap());
    assert!(!wake.wait_timeout(Duration::ZERO).unwrap());
    assert_eq!(s.drain_watch_hints(t).unwrap(), 1);
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    assert!(s.poll_due(t, 1).unwrap().is_empty());
    let report = s
        .poll_due(t + DELAY, 1)
        .unwrap()
        .pop()
        .unwrap()
        .result
        .unwrap();
    assert_eq!(report.sequence, 2);
    assert!(report.changes.is_some());
    assert_eq!(s.next_poll_deadline(), None);
}

#[test]
fn overflow_dominates_and_reconciles_immediately() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let signal = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    s.poll_due(t, 1).unwrap();
    fs::write(f.root.join("a"), "external").unwrap();
    signal.notify(false).unwrap();
    signal.notify(true).unwrap();
    signal.notify(false).unwrap();
    assert!(wake.wait_timeout(Duration::ZERO).unwrap());
    let report = s.poll_due(t, 1).unwrap().pop().unwrap().result.unwrap();
    assert_eq!(report.sequence, 2);
    assert!(report.changes.is_some());
}

#[test]
fn shared_wake_retains_independent_project_hints_under_budget() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    a.open(&mut s, "a");
    b.open(&mut s, "b");
    let t = Instant::now();
    let x = s.enable_watch_hints("a", t, DELAY, &wake).unwrap();
    let y = s.enable_watch_hints("b", t, DELAY, &wake).unwrap();
    s.poll_due(t, 2).unwrap();
    x.notify(true).unwrap();
    y.notify(true).unwrap();
    assert!(wake.wait_timeout(Duration::ZERO).unwrap());
    assert_eq!(s.drain_watch_hints(t).unwrap(), 2);
    let first = s.poll_due(t, 1).unwrap();
    assert_eq!(first[0].project_id, "a");
    assert_eq!(s.next_poll_deadline(), Some(t));
    assert_eq!(s.poll_due(t, 1).unwrap()[0].project_id, "b");
    assert_eq!(s.next_poll_deadline(), None);
}

#[test]
fn stale_callback_cannot_target_reopened_project() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let stale = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    let clone = stale.clone();
    stale.notify(true).unwrap();
    s.close("p", false).unwrap();
    assert!(clone.notify(true).is_err());
    f.open(&mut s, "p");
    let fresh = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    assert_eq!(s.poll_due(t, 1).unwrap().len(), 1);
    assert!(wake.wait_timeout(Duration::ZERO).unwrap());
    assert_eq!(s.drain_watch_hints(t).unwrap(), 0);
    assert!(stale.notify(false).is_err());
    assert!(s.poll_due(t, 1).unwrap().is_empty());
    fresh.notify(true).unwrap();
    assert_eq!(s.poll_due(t, 1).unwrap().len(), 1);
}

#[test]
fn disabling_and_dropping_owner_invalidates_callbacks() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let old = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    s.disable_polling("p").unwrap();
    assert!(old.notify(false).is_err());
    assert_eq!(s.next_poll_deadline(), None);
    let fresh = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    drop(s);
    assert!(fresh.notify(true).is_err());
}

#[test]
fn callback_during_backoff_does_not_bypass_retry() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let signal = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    s.poll_due(t, 1).unwrap();
    let missing = f.root.with_file_name("missing");
    fs::rename(&f.root, &missing).unwrap();
    signal.notify(true).unwrap();
    assert!(s.poll_due(t, 1).unwrap()[0].result.is_err());
    signal.notify(true).unwrap();
    assert!(s.poll_due(t, 1).unwrap().is_empty());
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    fs::rename(&missing, &f.root).unwrap();
    let report = s
        .poll_due(t + DELAY, 1)
        .unwrap()
        .pop()
        .unwrap()
        .result
        .unwrap();
    assert_eq!(report.sequence, 2);
}

#[test]
fn invalid_clock_or_budget_does_not_consume_pending_signal() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let signal = s.enable_watch_hints("p", t + DELAY, DELAY, &wake).unwrap();
    s.poll_due(t + DELAY, 1).unwrap();
    signal.notify(true).unwrap();
    assert!(s.drain_watch_hints(t).is_err());
    assert!(s.poll_due(t + DELAY, 0).is_err());
    assert_eq!(s.drain_watch_hints(t + DELAY).unwrap(), 1);
    assert_eq!(s.poll_due(t + DELAY, 1).unwrap().len(), 1);
}

#[test]
fn watcher_hint_preserves_unsaved_buffer_and_observes_conflict() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    let wake = WatchWake::new();
    f.open(&mut s, "p");
    let t = Instant::now();
    let p = s.project_mut("p").unwrap();
    let buffer = p.open_buffer("a").unwrap();
    p.edit("a", &buffer.text_sha256, "mine".into()).unwrap();
    let signal = s.enable_watch_hints("p", t, DELAY, &wake).unwrap();
    s.poll_due(t, 1).unwrap();
    fs::write(f.root.join("a"), "theirs").unwrap();
    signal.notify(true).unwrap();
    let report = s.poll_due(t, 1).unwrap().pop().unwrap().result.unwrap();
    assert_eq!(report.buffers["a"].status, BufferStatus::Conflict);
    assert_eq!(
        s.project("p").unwrap().buffer_view("a").unwrap().text,
        "mine"
    );
    assert_eq!(fs::read_to_string(f.root.join("a")).unwrap(), "theirs");
}
