use ai_ipc::delegation::Update;
use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

fn render(bytes: &[u8]) -> io::Result<Output> {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .arg("lab-watch-delegation")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    cli.stdin
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?
        .write_all(bytes)?;
    cli.wait_with_output()
}

#[test]
fn renders_only_typed_progress_and_requires_a_complete_terminal_frame() -> io::Result<()> {
    let generating = Update::Generating {
        prompt: 5,
        sampled: 1,
    }
    .encode()?;
    let cancelled = Update::Cancelled.encode()?;
    let output = render(&[generating, cancelled].concat())?;
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Generating: 1 sampled, 5 prompt tokens\nCancelled\n"
    );

    let truncated = render(&generating)?;
    assert!(!truncated.status.success());
    assert!(!String::from_utf8_lossy(&truncated.stdout).contains("Cancelled"));

    let terminal = Update::AwaitingReview {
        prompt: 5,
        completion: 2,
    }
    .encode()?;
    let mut tampered = terminal.to_vec();
    tampered.extend_from_slice(b"private untrusted bytes");
    let output = render(&tampered)?;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private"));
    Ok(())
}
