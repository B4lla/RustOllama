use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::{local_view::digest, reviewed::workbench::Workbench};
use serde_json::json;
use std::fmt::Write as _;
use std::io;

fn hex(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in digest(bytes) { let _ = write!(s, "{b:02x}"); }
    s
}
fn scope(workspace: &str) -> Result<Scope, Box<dyn std::error::Error>> {
    let err = |e| io::Error::other(format!("{e:?}"));
    Ok(Scope { owner:OwnerId::parse("owner").map_err(err)?,
        workspace:WorkspaceId::parse(workspace).map_err(err)?, project:None,
        conversation:Some(ConversationId::parse("chat").map_err(err)?) })
}
#[test]
fn workbench_imports_replaces_and_rejects_stale_actions() -> Result<(), Box<dyn std::error::Error>> {
    let a = scope("alpha")?;
    let b = scope("beta")?;
    let mut model = Workbench::new(a.clone());
    let text = "<p>café</p>";
    let bytes = serde_json::to_vec(&json!({
        "schema":1,"type":"reviewed_remote_html_source","trust":"untrusted_data","media":"text/html",
        "url":"https://example.com/a","sha256":hex(text.as_bytes()),"text":text,
        "body_bytes":text.len(),"http_bytes":text.len()+120,"transport_evidence":"1".repeat(64),
        "extraction":{"status":"lexical_source_only","more":false,"runs":[
            {"text":"café","start_byte":3,"end_byte":8,"sha256":hex("café".as_bytes())}
        ]}
    }))?;
    let hash = hex(&bytes);
    assert!(model.import_page(&b, 0, &bytes, &hash).is_err());
    let rev = model.import_page(&a, 0, &bytes, &hash)?;
    assert_eq!(rev, 1);
    assert_eq!(model.page(&a,rev,1,1)?["lines"][0]["text"],text);
    assert_eq!(model.fragment(&a,rev,0)?["text"],"café");
    assert_eq!(model.fragments(&a,rev,"café")?["hits"][0]["index"],0);
    assert!(model.fragment(&b,rev,0).is_err());
    assert!(model.import_page(&a,rev,&bytes,&"0".repeat(64)).is_err());
    assert_eq!(model.revision(),rev);
    let provider = json!({"results":[{"url":"https://example.org/","title":"Rust"}]}).to_string();
    let receipt = serde_json::to_vec(&json!({
        "schema":1,"type":"reviewed_search_results","provider":"searxng","trust":"untrusted_data",
        "endpoint":"https://search.example.com/search","query":"rust",
        "url":"https://search.example.com/search?format=json&q=rust",
        "sha256":hex(provider.as_bytes()),"transport_evidence":"1".repeat(64),
        "body_bytes":provider.len(),"http_bytes":provider.len()+120,"provider_json":provider,
        "results":[{"provider_index":0,"url":"https://example.org/","title":"Rust","snippet":"","trust":"untrusted_data","page_fetched":false}],"more":false
    }))?;
    let rev2 = model.import_search(&a,rev,&receipt,&hex(&receipt))?;
    assert!(model.page(&a,rev,1,1).is_err());
    assert!(model.page(&a,rev2,1,1).is_err());
    assert_eq!(model.select_result(&a,rev2,0)?["network_authorized"],false);
    assert!(model.select_result(&a,rev2,1).is_err());
    let rev3 = model.close(&a,rev2)?;
    assert!(model.select_result(&a,rev2,0).is_err());
    assert_eq!(model.view(&a,rev3)?["type"],"empty_browser_review");
    Ok(())
}
