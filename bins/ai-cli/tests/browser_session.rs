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

#[test]
fn searches_reviewed_catalog_and_extracts_only_exact_selected_document() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let notes = "Es un navegador de fuentes.\nPrueba.".as_bytes();
    let digest = hash(notes);
    let requests = [
        json!({"op":"find_all","query":"Prueba"}),
        json!({"op":"find_all","query":"MUST_NOT_APPEAR"}),
        json!({"op":"open","path":"notes.md"}),
        json!({"op":"excerpt","tab":1,"path":"notes.md","sha256":digest,"start":2,"lines":1}),
        json!({"op":"excerpt","tab":1,"path":"page.html","sha256":digest,"start":1,"lines":1}),
        json!({"op":"excerpt","tab":1,"path":"notes.md","sha256":"bad","start":1,"lines":1}),
        json!({"op":"excerpt","tab":1,"path":"notes.md","sha256":digest,"start":1,"lines":3}),
        json!({"op":"excerpt","tab":1,"path":"notes.md","sha256":digest,"start":1,"lines":1,"send_to_model":true}),
    ];
    let mut wire = Vec::new();
    for request in requests {
        serde_json::to_writer(&mut wire, &request)?;
        wire.push(b'\n');
    }
    let out = invoke(tmp.path(), &sha, &wire)?;
    assert!(out.status.success());
    let rows = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 8);
    assert_eq!(
        rows[0]["data"]["hits"],
        json!([{"path":"notes.md","sha256":digest,"line":2}])
    );
    assert_eq!(rows[1]["data"]["hits"], json!([]));
    let excerpt = &rows[3]["data"];
    assert_eq!(excerpt["trust"], "untrusted_data");
    assert_eq!(excerpt["document_sha256"], digest);
    assert_eq!(excerpt["excerpt_sha256"], hash(b"Prueba."));
    assert_eq!(excerpt["text"], "Prueba.");
    assert_eq!(excerpt["start_byte"], notes.len() - b"Prueba.".len());
    assert_eq!(excerpt["end_byte"], notes.len());
    assert_eq!(rows[4]["error"], "integrity");
    assert_eq!(rows[5]["error"], "invalid_digest");
    assert_eq!(rows[6]["error"], "invalid_range");
    assert_eq!(rows[7]["error"], "invalid_request");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("MUST_NOT_APPEAR"));
    Ok(())
}

#[test]
fn reload_rechecks_original_manifest_preserves_tabs_and_stops_on_changed_bytes() -> io::Result<()> {
    use std::io::{BufRead, BufReader};
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let expected = hash(&fs::read(tmp.path().join("page.html"))?);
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
    let mut request = |wire: Value| -> io::Result<Value> {
        writeln!(input, "{wire}")?;
        input.flush()?;
        let mut reply = String::new();
        output.read_line(&mut reply)?;
        Ok(serde_json::from_str(&reply)?)
    };
    assert_eq!(
        request(json!({"op":"open","path":"page.html"}))?["ok"],
        true
    );
    assert_eq!(
        request(json!({"op":"navigate","tab":1,"path":"notes.md"}))?["ok"],
        true
    );
    assert_eq!(request(json!({"op":"back","tab":1}))?["ok"], true);
    let reload = json!({"op":"reload","tab":1,"path":"page.html","sha256":expected});
    assert_eq!(request(reload.clone())?["data"]["reloaded"], true);
    assert_eq!(
        request(json!({"op":"tabs"}))?["data"]["tabs"][0]["can_forward"],
        true
    );
    fs::remove_file(tmp.path().join("page.html"))?;
    assert_eq!(
        request(json!({"op":"reload","tab":99,"path":"page.html","sha256":expected}))?["error"],
        "unknown_tab"
    );
    assert_eq!(request(reload)?["error"], "reload_failed");
    drop(request);
    let mut trailing = String::new();
    assert_eq!(output.read_line(&mut trailing)?, 0);
    drop(input);
    assert!(!child.wait()?.success());
    Ok(())
}

#[test]
fn reload_budget_is_bounded_and_invalid_requests_do_not_consume_it() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let expected = hash(&fs::read(tmp.path().join("page.html"))?);
    let mut wire = Vec::new();
    writeln!(wire, "{}", json!({"op":"open","path":"page.html"}))?;
    writeln!(
        wire,
        "{}",
        json!({"op":"reload","tab":1,"path":"page.html","sha256":"0".repeat(64)})
    )?;
    for _ in 0..9 {
        writeln!(
            wire,
            "{}",
            json!({"op":"reload","tab":1,"path":"page.html","sha256":expected})
        )?;
    }
    let out = invoke(tmp.path(), &sha, &wire)?;
    assert!(out.status.success());
    let rows = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 11);
    assert_eq!(rows[1]["error"], "integrity");
    assert!(rows[2..10].iter().all(|r| r["data"]["reloaded"] == true));
    assert_eq!(rows[10]["error"], "reload_limit");
    Ok(())
}

#[test]
fn static_preview_transfers_only_complete_reviewed_html_not_authority() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, sha) = fixture(tmp.path())?;
    let bytes = fs::read(tmp.path().join("page.html"))?;
    let hash = hash(&bytes);
    let requests = [
        json!({"op":"open","path":"page.html"}),
        json!({"op":"static_preview","tab":1,"path":"page.html","sha256":hash}),
        json!({"op":"static_preview","tab":1,"path":"page.html","sha256":hash,"execute":true}),
        json!({"op":"static_preview","tab":1,"path":"notes.md","sha256":hash}),
    ];
    let mut wire = Vec::new();
    for request in requests {
        writeln!(wire, "{request}")?;
    }
    let out = invoke(tmp.path(), &sha, &wire)?;
    assert!(out.status.success());
    let rows = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[1]["data"],
        json!({"schema":1,"type":"reviewed_static_html",
        "path":"page.html","sha256":hash,"source":String::from_utf8_lossy(&bytes)})
    );
    assert_eq!(rows[2]["error"], "invalid_request");
    assert_eq!(rows[3]["error"], "integrity");
    Ok(())
}
