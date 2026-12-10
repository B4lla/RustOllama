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
        "reviewed file checksum mismatch",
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

fn ir_capture(device: &str, value: f32) -> String {
    let mut trace = format!("OVP1\tir\t7265766965776564\nS\t{device}\t1,4\t1,1\t1\t1\n");
    for i in 0..6 {
        writeln!(trace, "T\t{i}\t1\t{:08x}", value.to_bits()).unwrap();
    }
    trace + "END\t6\n"
}

#[test]
fn ir_uses_two_reviewed_files_and_rejects_bad_hash_or_uncertain_device() {
    let dir = scratch();
    let xml = dir.path().join("model.xml");
    let bin = dir.path().join("model.bin");
    fs::write(&xml, b"reviewed graph fixture").unwrap();
    fs::write(&bin, b"reviewed weight fixture").unwrap();
    for path in [&xml, &bin] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let x = format!("{:x}", Sha256::digest(fs::read(&xml).unwrap()));
    let b = format!("{:x}", Sha256::digest(fs::read(&bin).unwrap()));
    let xml = xml.to_str().unwrap();
    let bin = bin.to_str().unwrap();
    let cpu = ir_capture("CPU", -1.0);
    let gpu = ir_capture("GPU.1", -1.0);
    let branch = |candidate: &str| {
        format!(
            "test \"$1\" = ir && test -f \"$3\" && test -f \"$4\" || exit 9\nif [ \"$2\" = CPU ]; then\n{}\nelse\n{}\nfi",
            report(&cpu),
            report(candidate)
        )
    };
    let res = fixture(&dir, &branch(&gpu), "4", &["ir", "CPU", xml, &x, bin, &b]);
    assert!(res.status.success(), "{res:?}");
    assert_eq!(res.stdout, cpu.as_bytes());

    let mode = ["ir-compare", "GPU.1", xml, &x, bin, &b, "0.0", "0.0"];
    let result = fixture(&dir, &branch(&gpu), "4", &mode);
    assert!(result.status.success(), "{result:?}");
    let out = String::from_utf8(result.stdout).unwrap();
    assert!(out.starts_with("OVI1\tGPU.1\tmodel_sha256="));
    assert!(out.contains("\tvalues=36\tmax_abs_error=0\tCPU_median_ns=1\tcandidate_median_ns=1\n"));
    rejected(
        fixture(&dir, &branch(&cpu), "4", &mode),
        "IR capture does not match",
    );
    rejected(
        fixture(&dir, &branch(&ir_capture("GPU.1", -0.5)), "4", &mode),
        "exceeded reviewed tolerance",
    );

    let mut bad = mode;
    let bad_digest = "0".repeat(64);
    bad[5] = &bad_digest;
    rejected(
        fixture(&dir, "touch ran-with-bad-hash", "4", &bad),
        "reviewed file checksum mismatch",
    );
    assert!(!dir.path().join("ran-with-bad-hash").exists());
    let mut nonfinite = mode;
    nonfinite[6] = "NaN";
    rejected(
        fixture(&dir, "touch ran-with-bad-tolerance", "4", &nonfinite),
        "invalid IR comparison tolerance",
    );
    assert!(!dir.path().join("ran-with-bad-tolerance").exists());
}

#[test]
fn roundtrip_reports_only_matching_import_for_reviewed_device() {
    let dir = scratch();
    let xml = dir.path().join("model.xml");
    let bin = dir.path().join("model.bin");
    fs::write(&xml, b"reviewed graph fixture").unwrap();
    fs::write(&bin, []).unwrap();
    for path in [&xml, &bin] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let x = format!("{:x}", Sha256::digest(fs::read(&xml).unwrap()));
    let b = format!("{:x}", Sha256::digest([]));
    let mode = [
        "ir-roundtrip",
        "NPU",
        xml.to_str().unwrap(),
        &x,
        bin.to_str().unwrap(),
        &b,
        "0",
        "0",
    ];
    let fresh = ir_capture("NPU", -1.0);
    let response = |imported: &str| format!("OVR1\t70\t3\n{fresh}{imported}");
    let test = |payload: &str| {
        let command = format!("test \"$1\" = ir-roundtrip || exit 9\n{}", report(payload));
        fixture(&dir, &command, "4", &mode)
    };

    let valid = response(&ir_capture("NPU", -1.0));
    let output = test(&valid);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.starts_with("OVC1\tNPU\tmodel_sha256="));
    assert!(text.contains("\tcompiled_bytes=70\tcompile_ns=1\texport_ns=3\timport_ns=1\t"));
    assert!(text.ends_with("\tvalues=36\tmax_abs_error=0\n"));
    rejected(
        test(&response(&ir_capture("CPU", -1.0))),
        "invalid compiled IR roundtrip",
    );
    rejected(
        test(&response(&ir_capture("NPU", -0.5))),
        "exceeded reviewed tolerance",
    );
    rejected(
        test(&valid.replace("OVR1\t70", "OVR1\t67108865")),
        "invalid compiled IR roundtrip",
    );
    rejected(
        test(&format!("OVR1\t70\t3\n{fresh}")),
        "invalid compiled IR roundtrip",
    );
    rejected(
        test(&format!("OVR1\t70\t3\n{fresh}{fresh}{fresh}")),
        "invalid compiled IR roundtrip",
    );
    rejected(
        test(&valid.replace("7265766965776564", "7374616c65")),
        "reviewed device, build or tolerance",
    );
}

#[test]
fn persists_only_verified_blob_and_loads_it_without_compiling() {
    let dir = scratch();
    let xml = dir.path().join("model.xml");
    let bin = dir.path().join("model.bin");
    fs::write(&xml, b"reviewed graph fixture").unwrap();
    fs::write(&bin, []).unwrap();
    for path in [&xml, &bin] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let x = format!("{:x}", Sha256::digest(fs::read(&xml).unwrap()));
    let b = format!("{:x}", Sha256::digest([]));
    let stash = dir.path().join("cache");
    let scope = "1".repeat(64);
    let device_review = "2".repeat(64);
    let driver_review = "3".repeat(64);
    let mut store = [
        "ir-cache-store",
        "CPU",
        xml.to_str().unwrap(),
        &x,
        bin.to_str().unwrap(),
        &b,
        stash.to_str().unwrap(),
        &scope,
        "1",
        &device_review,
        &driver_review,
    ];
    let run = ir_capture("CPU", -1.0);
    let runner = |imported: &str| {
        format!(
            "case \"$1\" in
            ir-cache-export)
                echo export >> calls
                printf 'OVX1\\t{}\\t8\\n'
                {}
                printf 'blob-123'
                ;;
            ir-cache-import)
                echo import >> calls
                [ \"$(cat)\" = blob-123 ] || exit 9
                {}
                ;;
            *) exit 99 ;;
        esac",
            run.len(),
            report(&run),
            report(imported)
        )
    };
    let bad = fixture(&dir, &runner(&ir_capture("CPU", 0.0)), "4", &store);
    rejected(bad, "imported output differs");
    assert!(!stash.exists());
    fs::remove_file(dir.path().join("calls")).unwrap();

    let script = runner(&run);
    let output = fixture(&dir, &script, "4", &store);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.starts_with("OVS1\tpublished\tOVK1:"));
    let receipt = text.split('\t').nth(2).unwrap();
    let artifact = stash.join(receipt.split(':').nth(1).unwrap());
    assert!(artifact.is_file());
    store[0] = "ir-cache-load";
    let mut load = store.to_vec();
    load.extend(["600", receipt]);

    let result = fixture(&dir, &script, "4", &load);
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).starts_with("OVH1\tCPU\tcompiled_bytes=8"));
    assert_eq!(
        fs::read_to_string(dir.path().join("calls")).unwrap(),
        "export\nimport\nimport\n"
    );

    let other_driver = "4".repeat(64);
    load[10] = &other_driver;
    rejected(
        fixture(&dir, &script, "4", &load),
        "cache receipt does not match",
    );
    load[10] = &driver_review;

    let saved = fs::read(&artifact).unwrap();
    let mut outdated = saved.clone();
    outdated[104..112].copy_from_slice(&1u64.to_be_bytes());
    fs::write(&artifact, outdated).unwrap();
    rejected(fixture(&dir, &script, "4", &load), "Stale");

    let mut corrupted = saved;
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(&artifact, corrupted).unwrap();
    rejected(fixture(&dir, &script, "4", &load), "Integrity");
    assert_eq!(
        fs::read_to_string(dir.path().join("calls")).unwrap(),
        "export\nimport\nimport\n"
    );
}
