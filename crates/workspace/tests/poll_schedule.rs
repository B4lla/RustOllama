#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{BufferStatus, ProjectSessions};
use std::{
    fs,
    path::PathBuf,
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
fn baseline_then_idle_and_coalesced_hints() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    f.open(&mut s, "p");
    let t = Instant::now();
    assert!(s.poll_due(t, 1).unwrap().is_empty());
    s.enable_polling("p", t, DELAY).unwrap();
    let first = s.poll_due(t, 1).unwrap().pop().unwrap().result.unwrap();
    assert_eq!(first.sequence, 1);
    assert!(first.changes.is_none());
    assert_eq!(s.next_poll_deadline(), None);
    fs::write(f.root.join("a"), "external").unwrap();
    s.notify_change("p", t, false).unwrap();
    s.notify_change("p", t + Duration::from_millis(100), false)
        .unwrap();
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    assert!(
        s.poll_due(t + Duration::from_millis(150), 1)
            .unwrap()
            .is_empty()
    );
    let next = s
        .poll_due(t + DELAY, 1)
        .unwrap()
        .pop()
        .unwrap()
        .result
        .unwrap();
    assert_eq!(next.sequence, 2);
    assert!(next.changes.is_some());
    assert_ne!(first.structure_sha256, next.structure_sha256);
    assert!(
        s.poll_due(t + Duration::from_secs(60), 1)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn overflow_expedites_and_dirty_buffer_is_not_overwritten() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    f.open(&mut s, "p");
    let t = Instant::now();
    let p = s.project_mut("p").unwrap();
    let buffer = p.open_buffer("a").unwrap();
    p.edit("a", &buffer.text_sha256, "mine".into()).unwrap();
    s.enable_polling("p", t, DELAY).unwrap();
    s.poll_due(t, 1).unwrap();
    fs::write(f.root.join("a"), "theirs").unwrap();
    s.notify_change("p", t, false).unwrap();
    let overflow = t + Duration::from_millis(10);
    s.notify_change("p", overflow, true).unwrap();
    let report = s
        .poll_due(overflow, 1)
        .unwrap()
        .pop()
        .unwrap()
        .result
        .unwrap();
    assert_eq!(report.buffers["a"].status, BufferStatus::Conflict);
    assert_eq!(
        s.project("p").unwrap().buffer_view("a").unwrap().text,
        "mine"
    );
    assert_eq!(fs::read_to_string(f.root.join("a")).unwrap(), "theirs");
}

#[test]
fn oldest_deadline_first_and_budget() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut s = ProjectSessions::default();
    a.open(&mut s, "z");
    b.open(&mut s, "a");
    let t = Instant::now();
    s.enable_polling("z", t, DELAY).unwrap();
    s.enable_polling("a", t + DELAY, DELAY).unwrap();
    let first = s.poll_due(t + DELAY, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].project_id, "z");
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    let second = s.poll_due(t + DELAY, 1).unwrap();
    assert_eq!(second[0].project_id, "a");
    assert_eq!(s.next_poll_deadline(), None);
}

#[test]
fn failure_isolated_and_retry_preserves_baseline() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut s = ProjectSessions::default();
    a.open(&mut s, "a");
    b.open(&mut s, "b");
    let t = Instant::now();
    s.enable_polling("a", t, DELAY).unwrap();
    s.enable_polling("b", t, DELAY).unwrap();
    for report in s.poll_due(t, 2).unwrap() {
        assert_eq!(report.result.unwrap().sequence, 1);
    }
    let missing = a.root.with_file_name("missing");
    fs::rename(&a.root, &missing).unwrap();
    s.notify_change("a", t, true).unwrap();
    s.notify_change("b", t, true).unwrap();
    let reports = s.poll_due(t, 2).unwrap();
    assert!(reports[0].result.is_err());
    assert_eq!(reports[1].result.as_ref().unwrap().sequence, 2);
    s.notify_change("a", t, true).unwrap();
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    assert!(s.poll_due(t + DELAY, 1).unwrap()[0].result.is_err());
    let retry = t + DELAY * 3;
    assert_eq!(s.next_poll_deadline(), Some(retry));
    fs::rename(&missing, &a.root).unwrap();
    fs::write(a.root.join("a"), "changed").unwrap();
    let recovered = s.poll_due(retry, 1).unwrap().pop().unwrap().result.unwrap();
    assert_eq!(recovered.sequence, 2);
    assert!(recovered.changes.is_some());
    assert_eq!(s.next_poll_deadline(), None);
}

#[test]
fn close_and_reopen_do_not_inherit_pending_schedule() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    f.open(&mut s, "p");
    let t = Instant::now();
    s.enable_polling("p", t, DELAY).unwrap();
    s.close("p", false).unwrap();
    assert_eq!(s.next_poll_deadline(), None);
    f.open(&mut s, "p");
    assert!(s.notify_change("p", t, true).is_err());
    s.enable_polling("p", t, DELAY).unwrap();
    s.disable_polling("p").unwrap();
    assert!(s.poll_due(t, 1).unwrap().is_empty());
}

#[test]
fn invalid_budget_clock_and_configuration_fail_closed() {
    let f = Fixture::new();
    let mut s = ProjectSessions::default();
    f.open(&mut s, "p");
    let t = Instant::now();
    assert!(s.enable_polling("p", t, Duration::ZERO).is_err());
    assert!(s.enable_polling("p", t, Duration::from_secs(6)).is_err());
    s.enable_polling("p", t + DELAY, DELAY).unwrap();
    assert!(s.enable_polling("p", t + DELAY, DELAY).is_err());
    assert!(s.poll_due(t, 1).is_err());
    assert!(s.poll_due(t + DELAY, 0).is_err());
    assert!(s.poll_due(t + DELAY, 5).is_err());
    assert_eq!(s.next_poll_deadline(), Some(t + DELAY));
    assert_eq!(s.poll_due(t + DELAY, 1).unwrap().len(), 1);
}
