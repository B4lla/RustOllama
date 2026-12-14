#![cfg(feature = "pty-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_terminal::pty::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufRead},
    thread,
    time::{Duration, Instant},
};

fn spec(dir: &tempfile::TempDir, size: Size) -> ManualPtySpec {
    fixture_spec(dir, size, "human_fixture")
}
fn fixture_spec(dir: &tempfile::TempDir, size: Size, entry: &str) -> ManualPtySpec {
    let exe = std::env::current_exe().unwrap();
    let expected = Sha256::digest(fs::read(&exe).unwrap()).into();
    ManualPtySpec::new(
        &exe,
        dir.path(),
        vec![
            "--ignored".into(),
            "--exact".into(),
            entry.into(),
            "--nocapture".into(),
        ],
        expected,
        size,
        8192,
    )
    .unwrap()
}
fn wait_for_marker(session: &mut Session, view: &OutputView, marker: &str, deadline: Instant) {
    loop {
        let page = view.page(0, 8192).unwrap();
        let data = String::from_utf8_lossy(&page.bytes);
        if data.contains(marker) {
            return;
        }
        let status = session.poll().unwrap();
        assert!(
            Instant::now() < deadline && status.exit.is_none(),
            "fixture marker missing: {marker}; {status:?}; output={data:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn explicit_review_required_before_open() {
    let dir = tempfile::tempdir().unwrap();
    let s = spec(&dir, Size { rows: 24, cols: 80 });
    let review = s.review_sha256();
    assert!(matches!(
        Session::open(s, review, false),
        Err(Error::Denied)
    ));
    let s = spec(&dir, Size { rows: 24, cols: 81 });
    assert!(matches!(
        Session::open(s, review, true),
        Err(Error::Changed)
    ));
}
#[test]
fn invalid_size_and_hash_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    assert!(matches!(
        ManualPtySpec::new(
            &exe,
            dir.path(),
            vec![],
            [0; 32],
            Size { rows: 0, cols: 80 },
            32
        ),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        ManualPtySpec::new(
            &exe,
            dir.path(),
            vec![],
            [0; 32],
            Size { rows: 24, cols: 80 },
            32
        ),
        Err(Error::Changed)
    ));
}
#[test]
#[ignore = "fixture only: selected by explicit PTY platform smoke"]
fn human_fixture() {
    if !std::path::Path::new(".pty-fixture").is_file() {
        return;
    }
    assert!(std::env::var_os("RUSTOLLAMA_PTY_CANARY").is_none());
    assert_eq!(std::env::var("TERM").as_deref(), Ok("dumb"));
    println!("fixture-ready");
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line).is_ok() && line.trim() == "hello" {
        println!("fixture-received");
        println!("fixture-final-output");
    } else {
        std::process::exit(7);
    }
}
#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_input_resize_and_exit() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let s = spec(&dir, Size { rows: 24, cols: 80 });
    let review = s.review_sha256();
    let mut session = Session::open(s, review, true).unwrap();
    let view = session.output_view();
    let deadline = Instant::now() + Duration::from_secs(10);
    wait_for_marker(&mut session, &view, "fixture-ready", deadline);
    session
        .resize(Size {
            rows: 30,
            cols: 100,
        })
        .unwrap();
    assert_eq!(
        session.poll().unwrap().size,
        Size {
            rows: 30,
            cols: 100
        }
    );
    session.write_input(b"hello\r\n").unwrap();
    loop {
        let s = session.poll().unwrap();
        let seen = String::from_utf8_lossy(&view.page(0, 8192).unwrap().bytes)
            .contains("fixture-received");
        if let Some(exit) = s.exit {
            if seen {
                assert!(exit.success);
                break;
            }
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(session.write_input(b"later"), Err(Error::Closed)));
    let mut close = session
        .start_close(CloseBudget::new(Duration::from_secs(6)).unwrap())
        .unwrap();
    let report = close
        .wait(Duration::from_secs(8))
        .unwrap()
        .expect("native close receipt");
    assert_eq!(report.outcome, CloseOutcome::Confirmed, "{report:?}");
    assert_eq!(report.scope, ScopeCleanup::NotRequested);
    let status = report.status.unwrap();
    assert!(status.io_released && status.reader_joined && status.exit.unwrap().success);
    assert!(
        matches!(status.reader, ReaderState::Eof | ReaderState::PeerClosed),
        "{status:?}"
    );
    assert!(
        String::from_utf8_lossy(&view.page(0, 8192).unwrap().bytes)
            .contains("fixture-final-output")
    );
    assert_eq!(close.poll().unwrap(), Some(report));
}

#[test]
#[ignore = "fixture only: selected by explicit PTY platform smoke"]
fn wait_for_stop_fixture() {
    if !std::path::Path::new(".pty-fixture").is_file() {
        return;
    }
    println!("fixture-stop-ready");
    thread::sleep(Duration::from_secs(25));
}

#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_close_reaps_running_child_and_reader() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let s = fixture_spec(&dir, Size { rows: 24, cols: 80 }, "wait_for_stop_fixture");
    let review = s.review_sha256();
    let mut session = Session::open(s, review, true).unwrap();
    let view = session.output_view();
    let until = Instant::now() + Duration::from_secs(10);
    wait_for_marker(&mut session, &view, "fixture-stop-ready", until);
    assert!(session.poll().unwrap().exit.is_none());
    let mut close = session
        .start_close(CloseBudget::new(Duration::from_secs(6)).unwrap())
        .unwrap();
    let report = close
        .wait(Duration::from_secs(8))
        .unwrap()
        .expect("native stop receipt");
    assert_eq!(report.outcome, CloseOutcome::Confirmed, "{report:?}");
    let status = report.status.unwrap();
    assert!(status.stop_requested && status.reader_joined && status.io_released);
    assert!(!status.exit.unwrap().success);
    assert_ne!(view.bounds().unwrap().1, ReaderState::Reading);
}

fn wait_worker<T>(mut sample: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(value) = sample() {
            return value;
        }
        assert!(Instant::now() < deadline, "terminal worker timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_worker_output(monitor: &worker::Monitor, marker: &str) -> OutputView {
    wait_worker(|| {
        let phase = monitor.phase().unwrap();
        assert!(!matches!(phase, worker::Phase::Finished(_)), "{phase:?}");
        let view = monitor.output_view().unwrap()?;
        let ready = matches!(phase, worker::Phase::Active(_))
            && String::from_utf8_lossy(&view.page(0, 8192).unwrap().bytes).contains(marker);
        ready.then_some(view)
    })
}

fn wait_worker_close(monitor: &worker::Monitor, expected: worker::CloseReason) -> Status {
    let finish = wait_worker(|| match monitor.phase().unwrap() {
        worker::Phase::Finished(finish) => Some(finish),
        _ => None,
    });
    let worker::Completion::Closed { reason, report } = finish else {
        panic!("no native close receipt: {finish:?}");
    };
    assert_eq!(reason, expected);
    assert_eq!(report.outcome, CloseOutcome::Confirmed, "{report:?}");
    assert_eq!(monitor.phase().unwrap(), worker::Phase::Finished(finish));
    let status = report.status.unwrap();
    assert!(status.io_released && status.reader_joined);
    status
}

#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_worker_interactive_and_auto_close() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let spec = spec(&dir, Size { rows: 24, cols: 80 });
    let review = spec.review_sha256();
    let budget = CloseBudget::new(Duration::from_secs(6)).unwrap();
    let handle = worker::Worker::launch(spec, review, true, budget).unwrap();
    let monitor = handle.monitor();
    let view = wait_worker_output(&monitor, "fixture-ready");

    let size = Size {
        rows: 36,
        cols: 107,
    };
    let mut resize = handle.resize(size).unwrap();
    assert_eq!(
        wait_worker(|| resize.poll().unwrap()),
        worker::ControlResult::Applied
    );
    let mut input = handle.input(b"hello\r\n").unwrap();
    assert_eq!(
        wait_worker(|| input.poll().unwrap()),
        worker::ControlResult::Applied
    );

    let status = wait_worker_close(&monitor, worker::CloseReason::ChildExited);
    assert!(status.exit.unwrap().success && !status.stop_requested);
    assert_eq!(status.size, size);
    let final_page = view.page(0, 8192).unwrap();
    let text = String::from_utf8_lossy(&final_page.bytes);
    assert!(text.contains("fixture-received") && text.contains("fixture-final-output"));
    assert!(matches!(handle.input(b"late"), Err(Error::Closed)));
}

#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_worker_drop_closes_running_child() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let spec = fixture_spec(&dir, Size { rows: 24, cols: 80 }, "wait_for_stop_fixture");
    let review = spec.review_sha256();
    let budget = CloseBudget::new(Duration::from_secs(6)).unwrap();
    let handle = worker::Worker::launch(spec, review, true, budget).unwrap();
    let monitor = handle.monitor();
    let _ = wait_worker_output(&monitor, "fixture-stop-ready");

    drop(handle);
    let status = wait_worker_close(&monitor, worker::CloseReason::Requested);
    assert!(status.stop_requested && !status.exit.unwrap().success);
}

#[test]
fn worker_requires_review_and_detects_changes_before_open() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("not-a-real-executable.exe");
    fs::write(&exe, b"reviewed").unwrap();
    let make_spec = || {
        ManualPtySpec::new(
            &exe,
            dir.path(),
            vec![],
            Sha256::digest(b"reviewed").into(),
            Size { rows: 24, cols: 80 },
            128,
        )
        .unwrap()
    };
    let budget = CloseBudget::new(Duration::from_secs(6)).unwrap();
    let spec = make_spec();
    let review = spec.review_sha256();
    assert!(matches!(
        worker::Worker::launch(spec, review, false, budget),
        Err(Error::Denied)
    ));
    assert!(matches!(
        worker::Worker::launch(make_spec(), [0; 32], true, budget),
        Err(Error::Changed)
    ));
    let spec = make_spec();
    fs::write(&exe, b"changed").unwrap();
    let worker = worker::Worker::launch(spec, review, true, budget).unwrap();
    let monitor = worker.monitor();
    wait_worker(|| match monitor.phase().unwrap() {
        worker::Phase::Finished(completion) => {
            assert_eq!(completion, worker::Completion::OpenFailed(Error::Changed));
            Some(())
        }
        _ => None,
    });
    assert!(monitor.output_view().unwrap().is_none());
}

#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_workers_keep_sessions_independent() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let launch = || {
        let spec = spec(&dir, Size { rows: 24, cols: 80 });
        let review = spec.review_sha256();
        worker::Worker::launch(
            spec,
            review,
            true,
            CloseBudget::new(Duration::from_secs(6)).unwrap(),
        )
        .unwrap()
    };
    let a = launch();
    let b = launch();
    let first = a.monitor();
    let second = b.monitor();
    let _ = wait_worker_output(&first, "fixture-ready");
    let second_view = wait_worker_output(&second, "fixture-ready");
    let mut input = a.input(b"hello\r\n").unwrap();
    assert_eq!(
        wait_worker(|| input.poll().unwrap()),
        worker::ControlResult::Applied
    );
    assert!(
        wait_worker_close(&first, worker::CloseReason::ChildExited)
            .exit
            .unwrap()
            .success
    );
    assert!(matches!(
        second.phase().unwrap(),
        worker::Phase::Active(Status { exit: None, .. })
    ));
    assert!(
        !String::from_utf8_lossy(&second_view.page(0, 8192).unwrap().bytes)
            .contains("fixture-received")
    );
    b.close().unwrap();
    assert!(wait_worker_close(&second, worker::CloseReason::Requested).stop_requested);
}

#[cfg(feature = "vt-lab")]
#[test]
#[ignore = "fixture only: selected by the real PTY viewport smoke"]
fn viewport_fixture() {
    if !std::path::Path::new(".pty-fixture").is_file() {
        return;
    }
    use std::io::Write;
    let mut out = io::stdout().lock();
    writeln!(out, "\x1b[31mVT_CELL\x1b[0m").unwrap();
    out.flush().unwrap();
    drop(out);
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "finish");
    println!("VT_END");
}

#[cfg(feature = "vt-lab")]
#[test]
#[ignore = "requires a Windows/Linux native PTY and a disposable fixture"]
fn native_pty_viewport_renders_styled_cells_and_final_output() {
    use ai_terminal::pty::display::{Color, Frame, Geometry, Update, Viewport};

    fn find_token(frame: &Frame<'_>, token: &str) -> Option<(u16, u16)> {
        let size = frame.geometry().size();
        let token = token.as_bytes();
        for row in 0..size.rows {
            for col in 0..=size.cols.checked_sub(u16::try_from(token.len()).ok()?)? {
                if token.iter().enumerate().all(|(i, byte)| {
                    frame
                        .cell(row, col + i as u16)
                        .is_some_and(|cell| cell.text.as_bytes() == [*byte])
                }) {
                    return Some((row, col));
                }
            }
        }
        None
    }

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let size = Size { rows: 24, cols: 80 };
    let spec = fixture_spec(&dir, size, "viewport_fixture");
    let review = spec.review_sha256();
    let budget = CloseBudget::new(Duration::from_secs(6)).unwrap();
    let handle = worker::Worker::launch(spec, review, true, budget).unwrap();
    let monitor = handle.monitor();
    let view = wait_worker_output(&monitor, "VT_CELL");
    let mut display = Viewport::new(view, Geometry::new(size).unwrap(), 10).unwrap();
    display.set_visible(false);
    assert_eq!(display.tick().unwrap(), Update::Hidden);
    assert!(display.frame().is_none());
    display.set_visible(true);
    assert_eq!(display.frame().unwrap().byte_cursor, 0);
    wait_worker(|| {
        display.tick().unwrap();
        let frame = display.frame().unwrap();
        let (row, col) = find_token(&frame, "VT_CELL")?;
        assert_eq!(frame.cell(row, col).unwrap().foreground, Color::Indexed(1));
        assert_eq!(frame.lost_bytes, 0);
        Some(())
    });

    let mut receipt = handle.input(b"finish\r\n").unwrap();
    assert_eq!(
        wait_worker(|| receipt.poll().unwrap()),
        worker::ControlResult::Applied
    );
    assert!(
        wait_worker_close(&monitor, worker::CloseReason::ChildExited)
            .exit
            .unwrap()
            .success
    );
    wait_worker(|| {
        matches!(
            display.tick().unwrap(),
            Update::Sample {
                remaining_bytes: 0,
                ..
            }
        )
        .then_some(())
    });
    let frame = display.frame().unwrap();
    assert!(find_token(&frame, "VT_END").is_some());
    assert_eq!(frame.lost_bytes, 0);
}

#[cfg(all(target_os = "linux", feature = "linux-session-lab"))]
mod linux_scope {
    use super::*;
    use rustix::{
        event::{PollFd, PollFlags, Timespec, poll},
        fd::OwnedFd,
        process::{Pid, PidfdFlags, getsid, pidfd_open},
    };
    use std::{
        os::unix::process::CommandExt,
        process::{Child, Command, Stdio},
    };

    fn spawn(entry: &str, dir: &std::path::Path) -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", entry])
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // The descendant must not share the leader's process group.
            .process_group(0)
            .spawn()
            .unwrap()
    }

    struct Unrelated(Child);
    impl Drop for Unrelated {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "fixture entry, not a standalone test"]
    fn sleeper() {
        assert!(std::path::Path::new(".pty-fixture").is_file());
        thread::sleep(Duration::from_secs(30));
    }

    #[test]
    #[ignore = "fixture entry, not a standalone test"]
    fn descendant() {
        let cwd = std::env::current_dir().unwrap();
        assert!(cwd.join(".pty-fixture").is_file());
        let mut leaf = spawn("linux_scope::sleeper", &cwd);
        fs::write(cwd.join("grandchild.pid"), leaf.id().to_string()).unwrap();
        let _ = leaf.wait();
    }

    #[test]
    #[ignore = "fixture entry, not a standalone test"]
    fn leader() {
        let cwd = std::env::current_dir().unwrap();
        assert!(cwd.join(".pty-fixture").is_file());
        let trunk = spawn("linux_scope::descendant", &cwd);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !cwd.join("grandchild.pid").is_file() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        fs::write(cwd.join("leader.pid"), std::process::id().to_string()).unwrap();
        fs::write(cwd.join("child.pid"), trunk.id().to_string()).unwrap();
        println!("session-tree-ready");
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "quit");
        // Deliberately leave descendants alive while our exit becomes waitable.
        drop(trunk);
    }

    fn pid(dir: &tempfile::TempDir, name: &str) -> Pid {
        let value = fs::read_to_string(dir.path().join(name)).unwrap();
        Pid::from_raw(value.parse().unwrap()).unwrap()
    }

    fn exited(fd: &OwnedFd) -> bool {
        let mut fds = [PollFd::new(fd, PollFlags::IN)];
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        poll(&mut fds, Some(&timeout)).unwrap();
        fds[0].revents().intersects(PollFlags::IN | PollFlags::HUP)
    }

    #[test]
    fn linux_scope_is_separately_reviewed() {
        let dir = tempfile::tempdir().unwrap();
        let s = spec(&dir, Size { rows: 24, cols: 80 });
        let digest = s.review_sha256();
        let scoped = s.with_linux_session_cleanup();
        let new_digest = scoped.review_sha256();
        assert_ne!(digest, new_digest);
        let scoped = scoped.with_linux_session_cleanup();
        assert_eq!(scoped.review_sha256(), new_digest);
        assert!(matches!(
            Session::open(scoped, digest, true),
            Err(Error::Changed)
        ));
    }

    fn check(native_exit: bool) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
        let mut unrelated = Unrelated(spawn("linux_scope::sleeper", dir.path()));
        let size = Size { rows: 24, cols: 80 };
        let spec = fixture_spec(&dir, size, "linux_scope::leader").with_linux_session_cleanup();
        let review = spec.review_sha256();
        let budget = CloseBudget::new(Duration::from_secs(6)).unwrap();
        let handle = worker::Worker::launch(spec, review, true, budget).unwrap();
        let monitor = handle.monitor();
        let _ = wait_worker_output(&monitor, "session-tree-ready");

        let leader = pid(&dir, "leader.pid");
        let child = pid(&dir, "child.pid");
        let grandchild = pid(&dir, "grandchild.pid");
        assert_eq!(getsid(Some(child)).unwrap(), leader);
        assert_eq!(getsid(Some(grandchild)).unwrap(), leader);
        assert_eq!(rustix::process::getpgid(Some(child)).unwrap(), child);
        assert_eq!(
            rustix::process::getpgid(Some(grandchild)).unwrap(),
            grandchild
        );
        let fds = [child, grandchild].map(|pid| pidfd_open(pid, PidfdFlags::empty()).unwrap());
        assert!(fds.iter().all(|fd| !exited(fd)));

        let expected = if native_exit {
            let mut receipt = handle.input(b"quit\r\n").unwrap();
            assert_eq!(
                wait_worker(|| receipt.poll().unwrap()),
                worker::ControlResult::Applied
            );
            worker::CloseReason::ChildExited
        } else {
            handle.close().unwrap();
            worker::CloseReason::Requested
        };
        let finish = wait_worker(|| match monitor.phase().unwrap() {
            worker::Phase::Finished(finish) => Some(finish),
            _ => None,
        });
        let worker::Completion::Closed { reason, report } = finish else {
            panic!("expected close report: {finish:?}");
        };
        assert_eq!(reason, expected);
        assert_eq!(report.scope, ScopeCleanup::LinuxSessionObservedEmpty);
        assert_eq!(report.outcome, CloseOutcome::Confirmed, "{report:?}");
        assert_eq!(report.status.unwrap().exit.unwrap().success, native_exit);
        assert!(fds.iter().all(exited));
        assert!(unrelated.0.try_wait().unwrap().is_none());
    }

    #[test]
    #[ignore = "requires Linux pidfds, real PTY and a disposable fixture"]
    fn native_linux_scope_manual_close() {
        check(false);
    }

    #[test]
    #[ignore = "requires Linux pidfds, real PTY and a disposable fixture"]
    fn native_linux_scope_natural_leader_exit() {
        check(true);
    }
}
