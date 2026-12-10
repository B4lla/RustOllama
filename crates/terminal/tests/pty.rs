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
