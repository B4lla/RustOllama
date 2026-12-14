use ai_ipc::delegation::{Correlation, Update};
use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

fn render(bytes: &[u8], correlated: bool) -> io::Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai-cli"));
    command.arg("lab-watch-delegation");
    if correlated {
        command.arg("--correlate");
    }
    let mut cli = command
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
    let output = render(&[generating, cancelled].concat(), false)?;
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Generating: 1 sampled, 5 prompt tokens\nCancelled\n"
    );

    let truncated = render(&generating, false)?;
    assert!(!truncated.status.success());
    assert!(!String::from_utf8_lossy(&truncated.stdout).contains("Cancelled"));

    let terminal = Update::AwaitingReview {
        prompt: 5,
        completion: 2,
    }
    .encode()?;
    let mut tampered = terminal.to_vec();
    tampered.extend_from_slice(b"private untrusted bytes");
    let output = render(&tampered, false)?;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private"));
    Ok(())
}

#[test]
fn the_correlated_client_keeps_a_safe_selector_after_an_interruption() -> io::Result<()> {
    let correlation = Correlation::new([1; 32], "task_2")?.encode();
    let truncated = render(&correlation, true)?;
    assert!(!truncated.status.success());
    assert_eq!(
        String::from_utf8_lossy(&truncated.stdout),
        format!("Run key: {}\nTask: task_2\n", "01".repeat(32))
    );

    let mut malformed = correlation.clone();
    malformed[38] = 27;
    let bad = render(&malformed, true)?;
    assert!(!bad.status.success());
    assert!(bad.stdout.is_empty());
    assert!(Correlation::new([0; 32], "task").is_err());
    assert!(Correlation::new([1; 32], &"x".repeat(129)).is_err());

    let good = render(
        &[correlation, Update::Cancelled.encode()?.to_vec()].concat(),
        true,
    )?;
    assert!(good.status.success());
    assert!(String::from_utf8_lossy(&good.stdout).ends_with("Task: task_2\nCancelled\n"));
    Ok(())
}
