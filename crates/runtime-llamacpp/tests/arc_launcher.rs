//! Offline comparison CLI, no physical device or GPU compatibility claim.
#![cfg(feature = "arc-lab")]
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

const REV: &str = "0123456789abcdef0123456789abcdef01234567";

fn capture(gpu: bool) -> String {
    let (backend, device) = if gpu {
        (
            "VULKAN",
            "D\tVULKAN\tIGPU\t56756c6b616e30\t-\t303030303a30303a30322e30\t-\t-",
        )
    } else {
        ("CPU", "D\tCPU\tCPU\t435055\t-\t-\t-\t-")
    };
    let mut trace = format!("AGP1\t{REV}\t{backend}\tGRAPH\n{device}\nG\t5\t4096\n");
    for trial in 0..6 {
        write!(trace, "T\t{trial}\t1\t{}\t2", 100 + trial).unwrap();
        for n in 0..4 {
            for m in 0..8 {
                let score: i32 = (0..64)
                    .map(|k| {
                        let a = (m * 3 + k + trial) % 11 - 5;
                        let b = (n * 7 + k * 2 + trial * 3) % 13 - 6;
                        a * b
                    })
                    .sum();
                write!(trace, "\t{:08x}", (score as f32).to_bits()).unwrap();
            }
        }
        trace.push('\n');
    }
    trace + "END\n"
}

fn compare(cpu: &Path, gpu: &Path, revision: &str, backend: &str, id: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arc-probe"))
        .arg("compare")
        .arg(cpu)
        .arg(gpu)
        .args([revision, backend, "Vulkan0", id])
        .output()
        .unwrap()
}

fn rejected(result: Output, diagnostic: &str) {
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(diagnostic),
        "{result:?}"
    );
}

#[test]
fn reports_exact_matmul_and_rejects_mismatched_runtime_identity() {
    let dir = tempdir().unwrap();
    let cpu = dir.path().join("cpu.agp1");
    let gpu = dir.path().join("gpu.agp1");
    fs::write(&cpu, capture(false)).unwrap();
    fs::write(&gpu, capture(true)).unwrap();
    #[cfg(unix)]
    for path in [&cpu, &gpu] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let id = "0000:00:02.0";
    let good = compare(&cpu, &gpu, REV, "VULKAN", id);
    assert!(good.status.success(), "{good:?}");
    assert_eq!(
        String::from_utf8_lossy(&good.stdout),
        format!(
            "AGC1\t{REV}\tVULKAN\tVulkan0\t{id}\tCPU_median_ns=103\tcandidate_median_ns=103\texact_matmul_fixture\n"
        )
    );
    rejected(
        compare(&cpu, &gpu, REV, "VULKAN", "0000:00:03.0"),
        "reviewed identity",
    );
    rejected(compare(&cpu, &gpu, REV, "SYCL", id), "reviewed identity");
    rejected(
        compare(
            &cpu,
            &gpu,
            "1111111111111111111111111111111111111111",
            "VULKAN",
            id,
        ),
        "reviewed identity",
    );
    rejected(compare(&cpu, &cpu, REV, "VULKAN", id), "reviewed identity");
    fs::write(&gpu, capture(true).replacen("T\t0", "T\t5", 1)).unwrap();
    rejected(compare(&cpu, &gpu, REV, "VULKAN", id), "invalid AGP1");
}
