#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
// Exercise the real packaged gate using a harmless test executable as
// the provider. No credentials, real Codex installation or shell needed.
use sha2::{Digest as _, Sha256};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::{Instant, timeout},
};
use win32job::{ExtendedLimitInfo, Job};

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn spawn(target: &Path) -> (Job, Child) {
    let digest = Sha256::digest(std::fs::read(target).unwrap());
    let mut limits = ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    let job = Job::create_with_limit_info(&limits).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_codex-launch-gate"))
        .arg(target)
        .arg(hex(&digest))
        .arg(hex(&[7; 32]))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    (job, child)
}
fn assign(job: &Job, child: &Child) {
    job.assign_process(child.raw_handle().unwrap() as isize)
        .unwrap();
    assert!(
        job.query_process_id_list()
            .unwrap()
            .contains(&(child.id().unwrap() as usize))
    );
}
#[tokio::test]
async fn gate_waits_for_release_and_acknowledges_exact_frame() {
    let target = std::env::current_exe().unwrap().canonicalize().unwrap();
    let (job, mut child) = spawn(&target);
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let mut byte = [0; 1];
    assert!(
        timeout(Duration::from_millis(100), output.read(&mut byte))
            .await
            .is_err()
    );
    assign(&job, &child);
    let mut frame = [0; 40];
    frame[..8].copy_from_slice(b"RACDX01!");
    frame[8..].copy_from_slice(&[7; 32]);
    input.write_all(&frame).await.unwrap();
    input.flush().await.unwrap();
    let mut ack = [0; 8];
    timeout(Duration::from_secs(5), output.read_exact(&mut ack))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&ack, b"RACDXOK!");
    drop(input);
    // Drain any harmless test-harness output before waiting for exit.
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(5), output.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    let wall = Instant::now() + Duration::from_secs(5);
    while !job.query_process_id_list().unwrap().is_empty() {
        assert!(Instant::now() < wall);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
#[tokio::test]
async fn wrong_fingerprint_never_acknowledges_or_launches() {
    let target = std::env::current_exe().unwrap().canonicalize().unwrap();
    let (job, mut child) = spawn(&target);
    assign(&job, &child);
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let mut frame = [0; 40];
    frame[..8].copy_from_slice(b"RACDX01!");
    frame[8..].copy_from_slice(&[8; 32]);
    input.write_all(&frame).await.unwrap();
    drop(input);
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(5), output.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert!(bytes.is_empty());
    let status = timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(125));
}
