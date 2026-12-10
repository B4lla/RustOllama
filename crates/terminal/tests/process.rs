use ai_domain::{OwnerId, WorkspaceId};
use ai_terminal::*;
use ai_tool_broker::{Authorized, Decision, Policy, Rule, Scope};
use sha2::{Digest, Sha256};
use std::{error::Error, fs, future::pending, time::Duration};

type TestResult = Result<(), Box<dyn Error>>;

// The test executable doubles as a controlled child, avoiding system shells.
// Normal cargo test has no marker in its cwd. A child runs exactly this test.
#[test]
#[ignore = "fixture launched explicitly by process tests"]
fn child_fixture() {
    let Ok(mode) = fs::read_to_string(".exec-probe-fixture") else {
        return;
    };
    match mode.as_str() {
        "success" => {
            println!("fixture-stdout");
            eprintln!("fixture-stderr");
        }
        "failure" => std::process::exit(7),
        "wait" => std::thread::sleep(Duration::from_secs(30)),
        "flood" => {
            for _ in 0..4096 {
                println!("{}", "x".repeat(128));
            }
        }
        _ => std::process::exit(9),
    }
}
fn scope() -> Result<Scope, Box<dyn Error>> {
    Ok(Scope {
        owner: OwnerId::parse("test")?,
        workspace: WorkspaceId::parse("test")?,
        project: None,
        conversation: None,
    })
}
fn spec(
    dir: &tempfile::TempDir,
    mode: &str,
    limits: Limits,
) -> Result<PreparedCommand, Box<dyn Error>> {
    fs::write(dir.path().join(".exec-probe-fixture"), mode)?;
    let exe = std::env::current_exe()?;
    let hash: [u8; 32] = Sha256::digest(fs::read(&exe)?).into();
    Ok(PreparedCommand::new(
        scope()?,
        &exe,
        dir.path(),
        vec![
            "--ignored".into(),
            "--exact".into(),
            "child_fixture".into(),
            "--nocapture".into(),
        ],
        hash,
        limits,
    )?)
}
fn auth(spec: &PreparedCommand) -> Result<Authorized, Box<dyn Error>> {
    let r = spec.request();
    let p = Policy::new(vec![Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision: Decision::Ask,
        fingerprint: Some(r.fingerprint),
    }]);
    let now = unix_ms()?;
    let grant = p
        .approve(r, now, now + 30_000)
        .map_err(|_| "approval rejected")?;
    Ok(p.authorize(r, Some(grant), now)
        .map_err(|_| "authorization rejected")?)
}
fn limits() -> Limits {
    Limits {
        timeout_ms: 10_000,
        output_bytes: 8192,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn captures_both_pipes_and_real_exit_status() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "success", limits())?;
    let a = auth(&s)?;
    let r = execute_trusted(s, a, pending()).await?;
    assert_eq!(r.outcome, Outcome::Exited);
    assert!(r.success && r.direct_child_reaped);
    assert_eq!(r.exit_code, Some(0));
    assert!(String::from_utf8_lossy(&r.stdout).contains("fixture-stdout"));
    assert!(String::from_utf8_lossy(&r.stderr).contains("fixture-stderr"));
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn nonzero_is_not_success() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "failure", limits())?;
    let a = auth(&s)?;
    let r = execute_trusted(s, a, pending()).await?;
    assert_eq!(r.outcome, Outcome::Exited);
    assert_eq!(r.exit_code, Some(7));
    assert!(!r.success);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn timeout_reaps_direct_child() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(
        &dir,
        "wait",
        Limits {
            timeout_ms: 200,
            output_bytes: 8192,
        },
    )?;
    let a = auth(&s)?;
    let r = execute_trusted(s, a, pending()).await?;
    assert_eq!(r.outcome, Outcome::TimedOut);
    assert!(r.direct_child_reaped);
    assert!(!r.success);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn cancellation_reaps_direct_child() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "wait", limits())?;
    let a = auth(&s)?;
    let r = execute_trusted(s, a, tokio::time::sleep(Duration::from_millis(100))).await?;
    assert_eq!(r.outcome, Outcome::Cancelled);
    assert!(r.direct_child_reaped);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn aggregate_output_limit() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(
        &dir,
        "flood",
        Limits {
            timeout_ms: 10_000,
            output_bytes: 512,
        },
    )?;
    let a = auth(&s)?;
    let r = execute_trusted(s, a, pending()).await?;
    assert_eq!(r.outcome, Outcome::OutputLimit);
    assert_eq!(r.stdout.len() + r.stderr.len(), 512);
    assert!(!r.success);
    assert!(r.direct_child_reaped);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn mismatched_authorization_denies_launch() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "success", limits())?;
    let a = auth(&s)?;
    let different = spec(
        &dir,
        "success",
        Limits {
            timeout_ms: 9999,
            output_bytes: 8192,
        },
    )?;
    assert!(matches!(
        execute_trusted(different, a, pending()).await,
        Err(ExecError::Unauthorized)
    ));
    Ok(())
}
#[test]
fn rejects_relative_paths_wrong_digest_and_invalid_limits() -> TestResult {
    let dir = tempfile::tempdir()?;
    let exe = std::env::current_exe()?;
    assert!(matches!(
        PreparedCommand::new(
            scope()?,
            std::path::Path::new("relative"),
            dir.path(),
            vec![],
            [0; 32],
            limits()
        ),
        Err(ExecError::UntrustedPath)
    ));
    assert!(matches!(
        PreparedCommand::new(scope()?, &exe, dir.path(), vec![], [0; 32], limits()),
        Err(ExecError::ChangedExecutable)
    ));
    assert!(matches!(
        PreparedCommand::new(
            scope()?,
            &exe,
            dir.path(),
            vec![],
            [0; 32],
            Limits {
                timeout_ms: 0,
                output_bytes: 8192
            }
        ),
        Err(ExecError::InvalidSpec)
    ));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn already_cancelled_does_not_spawn() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "success", limits())?;
    let a = auth(&s)?;
    let result = execute_trusted(s, a, std::future::ready(())).await?;
    assert_eq!(result.outcome, Outcome::Cancelled);
    assert!(!result.spawned && !result.direct_child_reaped);
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn streaming_reconstructs_both_retained_pipes() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "success", limits())?;
    let a = auth(&s)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut seq = 0;
    let r = execute_trusted_streaming(s, a, pending(), |chunk| {
        seq += 1;
        assert_eq!(chunk.sequence, seq);
        let target = match chunk.stream {
            OutputStream::Stdout => &mut out,
            OutputStream::Stderr => &mut err,
        };
        assert_eq!(chunk.offset, target.len());
        target.extend_from_slice(chunk.bytes);
        true
    })
    .await?;
    assert!(r.spawned && r.success);
    assert!(seq > 0);
    assert_eq!(out, r.stdout);
    assert_eq!(err, r.stderr);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn streaming_observer_can_cancel_and_does_not_exceed_cap() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(&dir, "flood", limits())?;
    let a = auth(&s)?;
    let mut bytes = 0;
    let r = execute_trusted_streaming(s, a, pending(), |chunk| {
        bytes += chunk.bytes.len();
        false
    })
    .await?;
    assert!(matches!(
        r.outcome,
        Outcome::Cancelled | Outcome::OutputLimit
    ));
    assert_eq!(bytes, r.stdout.len() + r.stderr.len());
    assert!(r.direct_child_reaped && !r.success);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn streaming_limit_emits_only_retained_prefix() -> TestResult {
    let dir = tempfile::tempdir()?;
    let s = spec(
        &dir,
        "flood",
        Limits {
            timeout_ms: 10000,
            output_bytes: 128,
        },
    )?;
    let a = auth(&s)?;
    let mut bytes = 0;
    let r = execute_trusted_streaming(s, a, pending(), |chunk| {
        bytes += chunk.bytes.len();
        true
    })
    .await?;
    assert_eq!(r.outcome, Outcome::OutputLimit);
    assert_eq!(bytes, 128);
    assert_eq!(bytes, r.stdout.len() + r.stderr.len());
    Ok(())
}
