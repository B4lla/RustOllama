#![cfg(feature = "pty-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_terminal::pty::*;
use sha2::{Digest, Sha256};
use std::{fs, io::{self, BufRead}, thread, time::{Duration, Instant}};

fn spec(dir: &tempfile::TempDir, size: Size) -> ManualPtySpec {
    let exe = std::env::current_exe().unwrap();
    let expected = Sha256::digest(fs::read(&exe).unwrap()).into();
    ManualPtySpec::new(&exe, dir.path(),
        vec!["--ignored".into(), "--exact".into(), "human_fixture".into(), "--nocapture".into()],
        expected, size, 8192).unwrap()
}
#[test]
fn explicit_review_required_before_open() {
    let dir = tempfile::tempdir().unwrap();
    let s = spec(&dir, Size { rows: 24, cols: 80 }); let review = s.review_sha256();
    assert!(matches!(Session::open(s, review, false), Err(Error::Denied)));
    let s = spec(&dir, Size { rows: 24, cols: 81 });
    assert!(matches!(Session::open(s, review, true), Err(Error::Changed)));
}
#[test]
fn invalid_size_and_hash_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    assert!(matches!(ManualPtySpec::new(&exe, dir.path(), vec![], [0; 32], Size { rows: 0, cols: 80 }, 32), Err(Error::Invalid)));
    assert!(matches!(ManualPtySpec::new(&exe, dir.path(), vec![], [0; 32], Size { rows: 24, cols: 80 }, 32), Err(Error::Changed)));
}
#[test]
#[ignore = "fixture only: selected by explicit PTY platform smoke"]
fn human_fixture() {
    if !std::path::Path::new(".pty-fixture").is_file() { return; }
    println!("fixture-ready");
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line).is_ok() && line.trim() == "hello" {
        println!("fixture-received");
    } else { std::process::exit(7); }
}
#[test]
#[ignore = "requires explicit Windows/Linux native PTY spike on disposable fixture"]
fn native_pty_input_resize_and_exit() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".pty-fixture"), b"fixture").unwrap();
    let s = spec(&dir, Size { rows: 24, cols: 80 }); let review = s.review_sha256();
    let mut session = Session::open(s, review, true).unwrap();
    let view = session.output_view();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&view.page(0, 8192).unwrap().bytes).contains("fixture-ready") {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session.resize(Size { rows: 30, cols: 100 }).unwrap();
    assert_eq!(session.poll().unwrap().size, Size { rows: 30, cols: 100 });
    session.write_input(b"hello\r\n").unwrap();
    loop {
        let s = session.poll().unwrap();
        let seen = String::from_utf8_lossy(&view.page(0, 8192).unwrap().bytes).contains("fixture-received");
        if let Some(exit) = s.exit {
            if seen { assert!(exit.success); break; }
        }
        assert!(Instant::now() < deadline); thread::sleep(Duration::from_millis(10));
    }
    session.release_io().unwrap();
    assert!(session.poll().unwrap().io_released);
    assert!(session.write_input(b"later").is_err());
}
