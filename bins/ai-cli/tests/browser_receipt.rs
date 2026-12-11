use ai_tool_broker::web_policy::browser::local_view::digest;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn hash(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in digest(bytes) {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn receipt() -> Value {
    let text = "<p>café</p>\n<script>ignored</script>\n<p>next</p>";
    let start = text.find("next").unwrap_or(0);
    json!({
        "schema":1,"type":"reviewed_remote_html_source","trust":"untrusted_data",
        "media":"text/html","url":"https://example.com/a","sha256":hash(text.as_bytes()),
        "text":text,"http_bytes":text.len()+120,"body_bytes":text.len(),
        "transport_evidence":"1".repeat(64),"extraction":{
            "status":"lexical_source_only","more":false,"runs":[
                {"text":"café","start_byte":3,"end_byte":8,"sha256":hash("café".as_bytes())},
                {"text":"next","start_byte":start,"end_byte":start+4,"sha256":hash(b"next")}
            ]
        }
    })
}

fn invoke(
    root: &Path,
    r: &Value,
    expected: Option<&str>,
    requests: &[Value],
) -> io::Result<Output> {
    let bytes = serde_json::to_vec(r)?;
    fs::write(root.join("receipt.json"), &bytes)?;
    let hash = hash(&bytes);
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["browser", "remote-receipt-session"])
        .arg(root)
        .args(["receipt.json", expected.unwrap_or(&hash)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin missing"))?;
    for request in requests {
        writeln!(stdin, "{request}")?;
    }
    drop(stdin);
    child.wait_with_output()
}

#[test]
fn import_search_cite_and_reload_without_network() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let r = receipt();
    let sha = r["sha256"].clone();
    let out = invoke(
        tmp.path(),
        &r,
        None,
        &[
            json!({"op":"catalog"}),
            json!({"op":"open","path":"remote.html"}),
            json!({"op":"receipt_fragments","tab":1,"path":"remote.html","sha256":sha,"query":"next"}),
            json!({"op":"receipt_fragment","tab":1,"path":"remote.html","sha256":sha,"index":1}),
            json!({"op":"excerpt","tab":1,"path":"remote.html","sha256":sha,"start":1,"lines":1}),
            json!({"op":"static_preview","tab":1,"path":"remote.html","sha256":sha}),
            json!({"op":"reload","tab":1,"path":"remote.html","sha256":sha}),
            json!({"op":"receipt_fragment","tab":1,"path":"remote.html","sha256":"0".repeat(64),"index":0}),
        ],
    )?;
    assert!(out.status.success());
    let rows = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(rows.len(), 8);
    assert_eq!(
        rows[0]["data"]["origin"]["authenticity"],
        "not_authenticated"
    );
    assert_eq!(rows[2]["data"]["hits"][0]["line"], 3);
    assert_eq!(rows[2]["data"]["hits"][0]["index"], 1);
    assert_eq!(rows[3]["data"]["text"], "next");
    assert_eq!(rows[3]["data"]["origin"], rows[0]["data"]["origin"]);
    assert_eq!(rows[4]["data"]["origin"], rows[0]["data"]["origin"]);
    assert_eq!(rows[5]["error"], "receipt_is_source_only");
    assert_eq!(rows[6]["data"]["reloaded"], true);
    assert_eq!(rows[7]["error"], "integrity");
    Ok(())
}

#[test]
fn reject_tampered_receipts_even_with_new_outer_review() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let r = receipt();
    let requests = [json!({"op":"catalog"})];
    let wrong = invoke(tmp.path(), &r, Some(&"0".repeat(64)), &requests)?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    for (field, replacement) in [
        ("url", json!("http://127.0.0.1/")),
        ("body_bytes", json!(1)),
        ("sha256", json!("0".repeat(64))),
        ("trust", json!("trusted")),
    ] {
        let mut r = receipt();
        r[field] = replacement;
        let wrong = invoke(tmp.path(), &r, None, &requests)?;
        assert!(!wrong.status.success() && wrong.stdout.is_empty());
    }
    let mut r = receipt();
    r["extraction"]["runs"][0]["start_byte"] = json!(4);
    let wrong = invoke(tmp.path(), &r, None, &requests)?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    let mut r = receipt();
    r["execute"] = json!(true);
    let wrong = invoke(tmp.path(), &r, None, &requests)?;
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    Ok(())
}
