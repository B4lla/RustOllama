use ai_tool_broker::web_policy::browser::local_view::digest;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn hash(data: &[u8]) -> String {
    let mut s = String::new();
    for b in digest(data) {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn fixture(root: &Path) -> io::Result<(Vec<u8>, String)> {
    let code = b"<script>fetch('https://example.com')</script>\nbody";
    let notes = "Es un navegador de fuentes.\nPrueba.".as_bytes();
    fs::write(root.join("page.html"), code)?;
    fs::write(root.join("notes.md"), notes)?;
    fs::write(root.join("unlisted.txt"), b"MUST_NOT_APPEAR")?;
    let manifest = serde_json::to_vec(&json!({"schema":1,"files":[
        {"path":"page.html","kind":"code_source","bytes":code.len(),"sha256":hash(code)},
        {"path":"notes.md","kind":"markdown_source","bytes":notes.len(),"sha256":hash(notes)}
    ]}))?;
    fs::write(root.join("bundle.json"), &manifest)?;
    let checksum = hash(&manifest);
    Ok((manifest, checksum))
}

fn invoke(root: &Path, manifest_sha: &str, requests: &[u8]) -> io::Result<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["browser", "session"])
        .arg(root)
        .args(["bundle.json", manifest_sha])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin missing"))?
        .write_all(requests)?;
    child.wait_with_output()
}

#[test]
fn browses_exact_local_snapshot_and_reports_inert_source() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let requests = br#"{"op":"catalog"}
{"op":"open","path":"page.html"}
{"op":"show","tab":1,"start":1,"lines":1}
{"op":"navigate","tab":1,"path":"notes.md"}
{"op":"find","tab":1,"query":"fuentes"}
{"op":"back","tab":1}
{"op":"tabs"}
{"op":"open","path":"unlisted.txt"}
{"op":"open","path":"page.html","execute":true}
{"op":"close","tab":1}
{"op":"show","tab":1,"start":1,"lines":1}
"#;
    let r = invoke(tmp.path(), &sha, requests)?;
    assert!(r.status.success(), "{r:?}");
    let rows = r
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 11);
    assert_eq!(
        rows[0]["data"]["documents"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(rows[2]["data"]["kind"], "code_source");
    assert_eq!(
        rows[2]["data"]["lines"][0]["text"],
        "<script>fetch('https://example.com')</script>"
    );
    assert_eq!(rows[4]["data"]["match_lines"], json!([1]));
    assert_eq!(rows[6]["data"]["tabs"][0]["can_forward"], true);
    assert_eq!(rows[7]["error"], "unknown_document");
    assert_eq!(rows[8]["error"], "invalid_request");
    assert_eq!(rows[10]["error"], "unknown_tab");
    assert!(!String::from_utf8_lossy(&r.stdout).contains("MUST_NOT_APPEAR"));
    Ok(())
}

#[test]
fn snapshot_has_no_output_if_reviewed_bytes_changed() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (manifest, sha) = fixture(tmp.path())?;
    let wrong = invoke(tmp.path(), &"0".repeat(64), b"")?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("manifest digest mismatch"));
    let old = fs::read(tmp.path().join("page.html"))?;
    let mut replacement = old.clone();
    replacement[0] = b'}';
    fs::write(tmp.path().join("page.html"), replacement)?;
    let wrong = invoke(tmp.path(), &sha, b"")?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("integrity"));
    assert_eq!(fs::read(tmp.path().join("bundle.json"))?, manifest);
    Ok(())
}

#[cfg(unix)]
#[test]
fn symlink_is_rejected_even_when_target_bytes_match() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    fs::rename(
        tmp.path().join("page.html"),
        outside.path().join("page.html"),
    )?;
    std::os::unix::fs::symlink(
        outside.path().join("page.html"),
        tmp.path().join("page.html"),
    )?;
    let r = invoke(tmp.path(), &sha, b"")?;
    assert!(!r.status.success() && r.stdout.is_empty());
    assert!(String::from_utf8_lossy(&r.stderr).contains("ordinary file"));
    Ok(())
}

#[test]
fn emits_one_inert_frame_without_filesystem_root_or_permissions() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let preview = |document: &str| {
        Command::new(env!("CARGO_BIN_EXE_ai-cli"))
            .args(["browser", "preview-frame"])
            .arg(tmp.path())
            .args(["bundle.json", &sha, document, "1"])
            .output()
    };
    let succeeded = preview("page.html")?;
    assert!(succeeded.status.success(), "{succeeded:?}");
    let row: Value = serde_json::from_slice(&succeeded.stdout)?;
    assert_eq!(row["schema"], 1);
    assert_eq!(row["type"], "inert_local_source");
    assert_eq!(row["path"], "page.html");
    assert_eq!(row["kind"], "code_source");
    assert_eq!(
        row["lines"][0]["text"],
        "<script>fetch('https://example.com')</script>"
    );
    for forbidden in ["root", "command", "url", "token", "permissions"] {
        assert!(row.get(forbidden).is_none());
    }
    let failure = preview("unlisted.txt")?;
    assert!(!failure.status.success() && failure.stdout.is_empty());
    Ok(())
}

#[test]
fn preview_uses_current_tab_and_already_verified_bytes() -> io::Result<()> {
    use std::io::{BufRead, BufReader};

    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["browser", "session"])
        .arg(tmp.path())
        .args(["bundle.json", &sha])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin missing"))?;
    let mut output = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout missing"))?,
    );
    let mut request = |wire: &str| -> io::Result<Value> {
        writeln!(input, "{wire}")?;
        input.flush()?;
        let mut reply = String::new();
        output.read_line(&mut reply)?;
        Ok(serde_json::from_str(&reply)?)
    };
    assert_eq!(
        request(r#"{"op":"open","path":"page.html"}"#)?["data"]["tab"],
        1
    );
    assert_eq!(
        request(r#"{"op":"navigate","tab":1,"path":"notes.md"}"#)?["ok"],
        true
    );
    fs::remove_file(tmp.path().join("notes.md"))?;
    let frame = request(r#"{"op":"preview","tab":1,"start":2}"#)?;
    assert_eq!(
        frame["data"],
        json!({"schema":1,"type":"inert_local_source","path":"notes.md",
            "kind":"markdown_source","total_lines":2,
            "lines":[{"line":2,"text":"Prueba.","clipped":false}]})
    );
    assert_eq!(
        request(r#"{"op":"preview","tab":1,"start":0}"#)?["error"],
        "invalid_range"
    );
    assert_eq!(
        request(r#"{"op":"preview","tab":1,"start":2,"path":"page.html"}"#)?["error"],
        "invalid_request"
    );
    assert_eq!(request(r#"{"op":"back","tab":1}"#)?["ok"], true);
    assert_eq!(
        request(r#"{"op":"preview","tab":1,"start":1}"#)?["data"]["path"],
        "page.html"
    );
    assert_eq!(request(r#"{"op":"close","tab":1}"#)?["ok"], true);
    assert_eq!(
        request(r#"{"op":"preview","tab":1,"start":1}"#)?["error"],
        "unknown_tab"
    );
    drop(input);
    assert!(child.wait()?.success());
    Ok(())
}
