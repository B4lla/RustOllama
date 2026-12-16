#![cfg(target_os = "linux")]
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Output, Stdio},
};
type TestResult = Result<(), Box<dyn std::error::Error>>;
fn cli(args: &[&str], input: &[u8]) -> Result<Output, std::io::Error> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input)?;
    }
    child.wait_with_output()
}
fn success(args: &[&str], input: &[u8]) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let out = cli(args, input)?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}
#[test]
fn explicit_import_verify_and_backup_diagnostic_share_canonical_store() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let d = dir.path().to_str().ok_or("invalid path")?;
    for a in [vec!["init", d], vec!["bind-local-owner", d, "alice"]] {
        assert!(cli(&a, b"")?.status.success());
    }
    let mut data = b"GGUF".to_vec();
    data.extend(3u32.to_le_bytes());
    data.extend(1u64.to_le_bytes());
    data.extend(0u64.to_le_bytes());
    data.push(0);
    let hash = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    let bytes = data.len().to_string();
    let mut args = vec![
        "lab-canonical-storage",
        d,
        "import-gguf",
        "m",
        "0",
        "w1",
        "mf1",
        &hash,
        &bytes,
        "1024",
        "65536",
        "262144",
        "32",
    ];
    assert!(!cli(&args, b"")?.status.success());
    args.push("--confirm");
    let r = success(&args, &data)?;
    assert_eq!(r["revision"], 1);
    assert_eq!(r["inference_authorized"], false);
    let r = success(
        &["lab-canonical-storage", d, "verify-gguf", "m", "1", "65536"],
        b"",
    )?;
    assert_eq!(r["weights_sha256"], hash);
    assert_eq!(r["physical_verified"], true);
    let r = success(
        &["lab-canonical-storage", d, "audit-cas", "32", "262144"],
        b"",
    )?;
    assert_eq!(r["missing"], 0);
    assert_eq!(r["corrupt"], 0);
    assert_eq!(r["cleanup_authorized"], false);
    let r = success(
        &[
            "lab-canonical-storage",
            d,
            "backup-preflight",
            "32",
            "262144",
        ],
        b"",
    )?;
    assert_eq!(r["backup_authorized"], false);
    assert_eq!(r["fixture_blocked"], true);
    assert!(!cli(&args, &data)?.status.success());
    Ok(())
}
