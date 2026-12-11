use ai_tool_broker::web_policy::browser::local_view::digest;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

fn hash(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in digest(bytes) {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn receipt() -> Value {
    let provider = json!({"results":[
        {"url":"https://example.com/a","title":"A","content":"<script>literal</script>"},
        {"url":"http://127.0.0.1/","title":"private"},
        {"url":"https://example.com/a","title":"duplicate"},
        {"url":"https://example.org/b","title":"B"}
    ]})
    .to_string();
    json!({
        "schema":1,"type":"reviewed_search_results","provider":"searxng","trust":"untrusted_data",
        "endpoint":"https://search.example.com/search","query":"rust",
        "url":"https://search.example.com/search?format=json&q=rust",
        "sha256":hash(provider.as_bytes()),"transport_evidence":"1".repeat(64),
        "body_bytes":provider.len(),"http_bytes":provider.len()+120,"provider_json":provider,
        "more":false,"results":[
            {"provider_index":0,"url":"https://example.com/a","title":"A","snippet":"<script>literal</script>","trust":"untrusted_data","page_fetched":false},
            {"provider_index":3,"url":"https://example.org/b","title":"B","snippet":"","trust":"untrusted_data","page_fetched":false}
        ]
    })
}

fn invoke(
    root: &Path,
    r: &Value,
    sub: &str,
    extra: &[&str],
    expected: Option<&str>,
) -> io::Result<Output> {
    let bytes = serde_json::to_vec(r)?;
    fs::write(root.join("search.json"), &bytes)?;
    let checksum = hash(&bytes);
    Command::new(env!("CARGO_BIN_EXE_ai-cli"))
        .args(["browser", sub])
        .arg(root)
        .args(["search.json", expected.unwrap_or(&checksum)])
        .args(extra)
        .output()
}

#[test]
fn offline_import_and_selection_rederive_provider_results() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let r = receipt();
    let out = invoke(tmp.path(), &r, "search-results", &[], None)?;
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(v["results"], r["results"]);
    assert_eq!(v["origin"]["authenticity"], "not_authenticated");
    let out = invoke(tmp.path(), &r, "search-select", &["1"], None)?;
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(v["result"]["url"], "https://example.org/b");
    assert_eq!(v["network_authorized"], false);
    for index in ["2", "01", "-1", "999"] {
        let bad = invoke(tmp.path(), &r, "search-select", &[index], None)?;
        assert!(!bad.status.success() && bad.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn rejects_mutated_results_even_after_outer_rehash() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let original = receipt();
    let bad = invoke(
        tmp.path(),
        &original,
        "search-results",
        &[],
        Some(&"0".repeat(64)),
    )?;
    assert!(!bad.status.success() && bad.stdout.is_empty());
    for (field, value) in [
        ("query", json!("different")),
        ("body_bytes", json!(1)),
        ("more", json!(true)),
        ("trust", json!("trusted")),
    ] {
        let mut r = receipt();
        r[field] = value;
        let bad = invoke(tmp.path(), &r, "search-results", &[], None)?;
        assert!(!bad.status.success() && bad.stdout.is_empty());
    }
    let mut r = receipt();
    r["results"][0]["url"] = json!("https://example.net/");
    let bad = invoke(tmp.path(), &r, "search-select", &["0"], None)?;
    assert!(!bad.status.success() && bad.stdout.is_empty());
    Ok(())
}

#[cfg(windows)]
#[test]
fn search_open_does_not_authorize_noninteractive_fetch() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let r = receipt();
    let bad = invoke(
        tmp.path(),
        &r,
        "search-open",
        &["0", "missing.exe", &"0".repeat(64)],
        None,
    )?;
    assert!(!bad.status.success() && bad.stdout.is_empty());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("interactive stdin/stderr"));
    Ok(())
}
