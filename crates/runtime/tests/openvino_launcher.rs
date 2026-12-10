//! Exercise the real CLI with deterministic protocol fixtures, not a device.
#![cfg(all(unix, feature = "native-probe-lab"))]
#![allow(clippy::unwrap_used)]

use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};
use tempfile::TempDir;

fn scratch() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn fixture(dir: &TempDir, body: &str, seconds: &str, mode: &[&str]) -> Output {
    let helper = dir.path().join("helper");
    let source = format!("#!/bin/sh\n{body}\n");
    fs::write(&helper, source.as_bytes()).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let digest = format!("{:x}", Sha256::digest(source.as_bytes()));
    invoke(dir, &digest, seconds, mode)
}

fn invoke(dir: &TempDir, digest: &str, seconds: &str, mode: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ov-probe"))
        .arg(dir.path().join("helper"))
        .arg(digest)
        .arg(dir.path())
        .args(["reviewed", seconds])
        .args(mode)
        .output()
        .unwrap()
}

fn graph(device: &str, incorrect: bool) -> String {
    let mut values = String::new();
    for i in 0..16 {
        let v = if incorrect {
            1.0
        } else {
            ((i as f32 - 8.0) / 8.0).max(0.0)
        };
        write!(values, "{:08x}", v.to_bits()).unwrap();
    }
    let mut trace = format!("OVP1\tgraph\t7265766965776564\nS\t{device}\t1,16\t1,16\t1\t1\n");
    for i in 0..6 {
        trace.push_str(&format!("T\t{i}\t1\t{values}\n"));
    }
    trace.push_str("END\t6\n");
    trace
}

fn report(text: &str) -> String {
    format!("cat <<'EOF_CAPTURE'\n{text}EOF_CAPTURE")
}

fn rejected(result: Output, diagnostic: &str) {
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(diagnostic),
        "{result:?}"
    );
}

#[test]
fn accepts_exact_npu_graph_but_not_cpu_fallback_or_wrong_results() {
    let dir = scratch();
    let npu = graph("NPU.0", false);
    let valid = fixture(&dir, &report(&npu), "4", &["graph", "NPU.0"]);
    assert!(valid.status.success(), "{valid:?}");
    assert_eq!(valid.stdout, npu.as_bytes());
    rejected(
        fixture(
            &dir,
            &report(&graph("CPU", false)),
            "4",
            &["graph", "NPU.0"],
        ),
        "capture does not match",
    );
    rejected(
        fixture(
            &dir,
            &report(&graph("NPU.0", true)),
            "4",
            &["graph", "NPU.0"],
        ),
        "numeric fixture mismatch",
    );
    rejected(
        fixture(&dir, &report(&npu), "4", &["graph", "AUTO"]),
        "invalid exact device",
    );
}

#[test]
fn rejects_stale_build_complete_output_from_failed_child_and_wrong_digest() {
    let dir = scratch();
    let inv = "OVP1\tinventory\t7265766965776564\nD\tCPU\t-\nEND\t1\n";
    let success = fixture(&dir, &report(inv), "4", &["inventory"]);
    assert!(success.status.success(), "{success:?}");
    assert_eq!(success.stdout, inv.as_bytes());
    rejected(
        fixture(
            &dir,
            &report(&inv.replace("7265766965776564", "7374616c65")),
            "4",
            &["inventory"],
        ),
        "capture does not match",
    );
    rejected(
        fixture(
            &dir,
            &format!("{}\nexit 9", report(inv)),
            "4",
            &["inventory"],
        ),
        "native probe failed",
    );
    rejected(
        invoke(&dir, &"0".repeat(64), "4", &["inventory"]),
        "binary checksum mismatch",
    );
}

#[test]
fn times_out_and_reaps_the_direct_helper_without_publishing() {
    let dir = scratch();
    let out = fixture(
        &dir,
        "echo $$ > child.pid\nwhile :; do :; done",
        "1",
        &["inventory"],
    );
    rejected(out, "deadline exceeded");
    let pid = fs::read_to_string(dir.path().join("child.pid")).unwrap();
    let status = Command::new("/bin/sh")
        .args(["-c", "kill -0 \"$1\" 2>/dev/null", "check", pid.trim()])
        .status()
        .unwrap();
    assert!(!status.success(), "timed-out direct child survived");
}

#[test]
fn bounds_both_streams_and_rejects_truncated_protocol() {
    let dir = scratch();
    rejected(
        fixture(&dir, "exec head -c 262145 /dev/zero", "4", &["inventory"]),
        "output limit",
    );
    rejected(
        fixture(
            &dir,
            "exec head -c 1048577 /dev/zero >&2",
            "4",
            &["inventory"],
        ),
        "output limit",
    );
    rejected(
        fixture(
            &dir,
            &report("OVP1\tinventory\t7265766965776564\n"),
            "4",
            &["inventory"],
        ),
        "invalid OVP1 capture",
    );
}

#[test]
fn compares_serially_and_never_accepts_baseline_in_place_of_candidate() {
    let dir = scratch();
    let cpu = report(&graph("CPU", false));
    let npu = report(&graph("NPU.0", false));
    let serial = format!(
        "if [ \"$2\" = CPU ]; then\n touch baseline-seen\n {cpu}\nelse\n test -f baseline-seen || exit 7\n {npu}\nfi"
    );
    let result = fixture(&dir, &serial, "4", &["graph-compare", "NPU.0"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stdout,
        b"OVG1\tNPU.0\tCPU_median_ns=1\tcandidate_median_ns=1\texact_ReLU_fixture\n"
    );
    rejected(
        fixture(&dir, &cpu, "4", &["graph-compare", "NPU.0"]),
        "capture does not match",
    );
    rejected(
        fixture(&dir, &cpu, "4", &["graph-compare", "CPU"]),
        "requires an exact GPU or NPU",
    );
}
