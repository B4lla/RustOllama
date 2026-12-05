use std::{io, process::Command};

#[test]
fn doctor_discloses_missing_capabilities() -> io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["doctor", "--json"])
        .output()?;
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"schema_version\":1"));
    assert!(text.contains("\"hardware\":\"not_probed\""));
    assert!(text.contains("\"daemon\":\"foundation_only\""));
    assert!(output.stderr.is_empty());
    Ok(())
}

#[test]
fn unknown_command_fails() -> io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["node", "pair"])
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    Ok(())
}
