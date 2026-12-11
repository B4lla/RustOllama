use ai_tool_broker::web_policy::browser::local_view::digest;
use serde_json::Value;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const SOURCE: &[u8] = b"<script>literal & text</script>\npreview-safe text";

fn hash(bytes: &[u8]) -> String {
    let mut result = String::new();
    for byte in digest(bytes) {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn reply(body: &[u8]) -> Vec<u8> {
    let mut data = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    data.extend_from_slice(body);
    data
}

fn serve(
    payload: Vec<u8>,
    run: impl FnOnce(u16) -> io::Result<Output>,
) -> io::Result<(Output, String)> {
    serve_with_hold(payload, Duration::ZERO, run)
}

fn serve_with_hold(
    payload: Vec<u8>,
    hold_after_reply: Duration,
    run: impl FnOnce(u16) -> io::Result<Output>,
) -> io::Result<(Output, String)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let acceptor = listener.try_clone()?;
    let server = thread::spawn(move || {
        let start = Instant::now();
        let mut connection = loop {
            match acceptor.accept() {
                Ok((socket, from)) if from.ip() == Ipv4Addr::LOCALHOST => break socket,
                Ok(_) => return Err(io::Error::other("non-loopback client")),
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(5) =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e),
            }
        };
        connection.set_nonblocking(false)?;
        connection.set_read_timeout(Some(Duration::from_secs(3)))?;
        connection.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut request = Vec::new();
        while request.len() < 2048 && !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            connection.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        let mut pending = payload.as_slice();
        while !pending.is_empty() {
            let size = pending.len().min(53);
            match connection.write_all(&pending[..size]) {
                Ok(()) => pending = &pending[size..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                    ) =>
                {
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        thread::sleep(hold_after_reply);
        String::from_utf8(request).map_err(io::Error::other)
    });
    let outcome = run(port);
    drop(listener);
    let request = server
        .join()
        .map_err(|_| io::Error::other("fixture listener panicked"))??;
    Ok((outcome?, request))
}

fn frame(port: u16, expected: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args([
            "browser",
            "localhost-source-frame",
            &port.to_string(),
            "public/source.html",
            expected,
            "1",
        ])
        .output()
}

#[test]
fn renders_exact_reviewed_http_source_but_never_gives_webview_a_url() -> io::Result<()> {
    let (result, request) = serve(reply(SOURCE), |port| frame(port, &hash(SOURCE)))?;
    assert!(result.status.success(), "{result:?}");
    assert!(request.starts_with("GET /public/source.html HTTP/1.1\r\nHost: 127.0.0.1:"));
    assert!(request.contains("Accept-Encoding: identity\r\n"));
    assert!(!request.contains("Cookie") && !request.contains("Authorization"));
    let frame: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(frame["type"], "inert_local_source");
    assert_eq!(frame["path"], "public/source.html");
    assert_eq!(frame["kind"], "code_source");
    assert_eq!(frame["lines"][0]["text"], "<script>literal & text</script>");
    for key in ["url", "port", "host", "credentials", "headers"] {
        assert!(frame.get(key).is_none());
    }
    Ok(())
}

#[test]
fn catalog_and_paging_reuse_one_network_snapshot() -> io::Result<()> {
    let (result, _) = serve(reply(SOURCE), |port| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
            .args([
                "browser",
                "localhost-session",
                &port.to_string(),
                "public/source.html",
                &hash(SOURCE),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?
            .write_all(
                br#"{"op":"catalog"}
{"op":"open","path":"public/source.html"}
{"op":"preview","tab":1,"start":2}
{"op":"open","path":"missing.html"}
{"op":"show","tab":1,"start":1,"lines":2}
"#,
            )?;
        child.wait_with_output()
    })?;
    assert!(result.status.success(), "{result:?}");
    let rows = result
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["data"]["documents"][0]["sha256"], hash(SOURCE));
    assert_eq!(rows[2]["data"]["lines"][0]["text"], "preview-safe text");
    assert_eq!(rows[3]["error"], "unknown_document");
    assert_eq!(rows[4]["data"]["total_lines"], 2);
    Ok(())
}

#[test]
fn declines_unreviewed_bytes_redirect_unsupported_or_incomplete_response() -> io::Result<()> {
    let fixtures: &[(&[u8], &str)] = &[
        (b"HTTP/1.1 302 Found\r\nLocation: https://example.invalid/\r\nContent-Length: 0\r\n\r\n", "without redirects"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 1\r\n\r\nx", "only supported text"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 524289\r\n\r\n", "bounded content length"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: 1\r\n\r\nx", "ambiguous or stateful"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx", "ambiguous or stateful"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nx", "body was incomplete"),
        (b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\n\r\nxx", "exceeds declared length"),
    ];
    let (wrong, _) = serve(reply(SOURCE), |port| frame(port, &hash(b"other")))?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("integrity"));
    for (wire, expected) in fixtures {
        let (result, _) = serve(wire.to_vec(), |port| frame(port, &hash(SOURCE)))?;
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(expected),
            "{result:?}"
        );
    }
    Ok(())
}

#[test]
fn cannot_supply_hosts_ambiguous_routes_or_unreviewed_digest() -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let expected = hash(SOURCE);
    for (port_arg, route, sha) in [
        ("443", "x", expected.as_str()),
        ("192.0.2.1:8080", "x", expected.as_str()),
        (&port, "https://example.invalid/x", expected.as_str()),
        (&port, "/x", expected.as_str()),
        (&port, "../x", expected.as_str()),
        (&port, "x?a=1", expected.as_str()),
        (&port, "x%2fy", expected.as_str()),
        (&port, "x", "missing"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
            .args([
                "browser",
                "localhost-source-frame",
                port_arg,
                route,
                sha,
                "1",
            ])
            .output()?;
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
    }
    assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    Ok(())
}

#[test]
fn rejects_a_connection_that_does_not_finish_within_the_capture_deadline() -> io::Result<()> {
    let (result, _) = serve_with_hold(reply(SOURCE), Duration::from_millis(3300), |port| {
        frame(port, &hash(SOURCE))
    })?;
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("deadline"), "{error}");
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires installed WebView2 Runtime and the explicitly built Windows host"]
fn windows_hosted_loopback_source_preview() -> io::Result<()> {
    windows_view(false)
}

#[cfg(windows)]
#[test]
#[ignore = "requires installed WebView2 Runtime and the explicitly built Windows host"]
fn windows_hosted_loopback_owner_preview() -> io::Result<()> {
    windows_view(true)
}

#[cfg(windows)]
fn windows_host() -> io::Result<std::path::PathBuf> {
    let host = std::env::var_os("RUSTOLLAMA_F11_LOOPBACK_HOST")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("set RUSTOLLAMA_F11_LOOPBACK_HOST to the lab EXE"))?;
    assert!(host.is_absolute());
    Ok(host)
}

#[cfg(windows)]
fn windows_identity(host: &std::path::Path, port: u16) -> io::Result<u64> {
    let result = Command::new(host)
        .args([
            "--loopback-review",
            &std::process::id().to_string(),
            &port.to_string(),
        ])
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let review: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(review["schema"], 1);
    assert_eq!(review["pid"], std::process::id());
    assert_eq!(review["port"], port);
    review["started_utc_ticks"]
        .as_u64()
        .ok_or_else(|| io::Error::other("no exact start time"))
}

#[cfg(windows)]
fn windows_view(owned: bool) -> io::Result<()> {
    use std::{fs, path::Path};

    let host = windows_host()?;
    let host_sha = hash(&fs::read(&host)?);
    let cli = env!("CARGO_BIN_EXE_ai-cli");
    let cli_sha = hash(&fs::read(cli)?);
    let gui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/browser/local-viewer.ps1");
    let (result, wire) = serve(reply(SOURCE), |port| {
        let mut command = Command::new("pwsh");
        command
            .args(["-NoLogo", "-NoProfile", "-STA", "-File"])
            .arg(gui)
            .args([
                "-Cli",
                cli,
                "-CliSha256",
                &cli_sha,
                "-LocalPort",
                &port.to_string(),
                "-Route",
                "public/source.html",
                "-SourceSha256",
                &hash(SOURCE),
                "-PreviewHost",
            ])
            .arg(&host)
            .args(["-PreviewHostSha256", &host_sha, "-SmokeTest"]);
        if owned {
            command.args([
                "-ServerPid",
                &std::process::id().to_string(),
                "-ServerStartedUtcTicks",
                &windows_identity(&host, port)?.to_string(),
            ]);
        }
        command.output()
    })?;
    assert!(
        result.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(wire.starts_with("GET /public/source.html HTTP/1.1\r\n"));
    let stdout = String::from_utf8_lossy(&result.stdout);
    let pass = if owned {
        "PASS: owner-verified localhost source through WinForms and WebView2"
    } else {
        "PASS: reviewed localhost source through WinForms and WebView2"
    };
    assert!(stdout.contains(pass), "{stdout}");
    println!("{stdout}");
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the explicitly built Windows ownership verifier"]
fn windows_hosted_loopback_owner_rejects_mismatch_before_request() -> io::Result<()> {
    let host = windows_host()?;
    let host_sha = hash(&std::fs::read(&host)?);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let start = windows_identity(&host, port)?;
    let result = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args([
            "browser",
            "localhost-owned-session",
            &port.to_string(),
            "public/source.html",
            &hash(SOURCE),
            &std::process::id().to_string(),
            &(start + 1).to_string(),
        ])
        .arg(&host)
        .arg(&host_sha)
        .output()?;
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("process or socket did not match"),
        "{result:?}"
    );
    assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    let any = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let any_port = any.local_addr()?.port();
    let result = Command::new(&host)
        .args([
            "--loopback-review",
            &std::process::id().to_string(),
            &any_port.to_string(),
        ])
        .output()?;
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    let result = Command::new(&host)
        .args([
            "--loopback-check",
            &std::process::id().to_string(),
            &port.to_string(),
            &start.to_string(),
            "connected",
            &(if port == 55000 { 55001 } else { 55000 }).to_string(),
        ])
        .output()?;
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{result:?}"
    );
    println!("PASS: owner mismatch, wildcard listener and absent connected tuple rejected");
    Ok(())
}

#[test]
fn explicit_loopback_reload_reconnects_only_to_reviewed_route_and_invalidates_changed_body()
-> io::Result<()> {
    use serde_json::json;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let server = thread::spawn(move || -> io::Result<()> {
        for body in [SOURCE, SOURCE, b"changed"] {
            let start = Instant::now();
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e),
                }
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            socket.set_write_timeout(Some(Duration::from_secs(3)))?;
            let mut request = Vec::new();
            while request.len() < 2048 && !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte)?;
                request.push(byte[0]);
            }
            assert!(request.starts_with(b"GET /public/source.html HTTP/1.1\r\n"));
            socket.write_all(&reply(body))?;
        }
        Ok(())
    });
    let expected = hash(SOURCE);
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args([
            "browser",
            "localhost-session",
            &port.to_string(),
            "public/source.html",
            &expected,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin missing"))?;
    let reload = json!({"op":"reload","tab":1,"path":"public/source.html","sha256":expected});
    for request in [
        json!({"op":"open","path":"public/source.html"}),
        json!({"op":"reload","tab":1,"path":"other.html","sha256":expected}),
        reload.clone(),
        reload,
        json!({"op":"show","tab":1,"start":1,"lines":1}),
    ] {
        writeln!(input, "{request}")?;
    }
    drop(input);
    let out = child.wait_with_output()?;
    server
        .join()
        .map_err(|_| io::Error::other("fixture listener panicked"))??;
    assert!(!out.status.success());
    let rows = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1]["error"], "integrity");
    assert_eq!(rows[2]["data"]["reloaded"], true);
    assert_eq!(rows[3]["error"], "reload_failed");
    Ok(())
}
