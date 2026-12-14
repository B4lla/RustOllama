use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::{local_view::digest, reviewed::workbench::Workbench};
use serde_json::json;
use std::fmt::Write as _;
use std::io;

fn hex(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in digest(bytes) {
        let _ = write!(s, "{b:02x}");
    }
    s
}
fn scope(workspace: &str) -> Result<Scope, Box<dyn std::error::Error>> {
    let err = |e| io::Error::other(format!("{e:?}"));
    Ok(Scope {
        owner: OwnerId::parse("owner").map_err(err)?,
        workspace: WorkspaceId::parse(workspace).map_err(err)?,
        project: None,
        conversation: Some(ConversationId::parse("chat").map_err(err)?),
    })
}
#[test]
fn workbench_imports_replaces_and_rejects_stale_actions() -> Result<(), Box<dyn std::error::Error>>
{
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
    assert_eq!(model.page(&a, rev, 1, 1)?["lines"][0]["text"], text);
    assert_eq!(model.fragment(&a, rev, 0)?["text"], "café");
    assert_eq!(model.fragments(&a, rev, "café")?["hits"][0]["index"], 0);
    assert!(model.fragment(&b, rev, 0).is_err());
    assert!(model.import_page(&a, rev, &bytes, &"0".repeat(64)).is_err());
    assert_eq!(model.revision(), rev);
    let provider = json!({"results":[{"url":"https://example.org/","title":"Rust"}]}).to_string();
    let receipt = serde_json::to_vec(&json!({
        "schema":1,"type":"reviewed_search_results","provider":"searxng","trust":"untrusted_data",
        "endpoint":"https://search.example.com/search","query":"rust",
        "url":"https://search.example.com/search?format=json&q=rust",
        "sha256":hex(provider.as_bytes()),"transport_evidence":"1".repeat(64),
        "body_bytes":provider.len(),"http_bytes":provider.len()+120,"provider_json":provider,
        "results":[{"provider_index":0,"url":"https://example.org/","title":"Rust","snippet":"","trust":"untrusted_data","page_fetched":false}],"more":false
    }))?;
    let rev2 = model.import_search(&a, rev, &receipt, &hex(&receipt))?;
    assert!(model.page(&a, rev, 1, 1).is_err());
    assert!(model.page(&a, rev2, 1, 1).is_err());
    assert_eq!(
        model.select_result(&a, rev2, 0)?["network_authorized"],
        false
    );
    assert!(model.select_result(&a, rev2, 1).is_err());
    let rev3 = model.close(&a, rev2)?;
    assert!(model.select_result(&a, rev2, 0).is_err());
    assert_eq!(model.view(&a, rev3)?["type"], "empty_browser_review");
    Ok(())
}

#[test]
fn context_handoff_requires_exact_single_use_ask_and_current_revision()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_tool_broker::web_policy::browser::reviewed::workbench::ContextSelection;
    use ai_tool_broker::{Action, Decision, Policy, Rule};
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
    let rev = model.import_page(&a, 0, &bytes, &hex(&bytes))?;
    let policy = Policy::new(vec![Rule {
        scope: a.clone(),
        action: Action::Read,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let grant =
        |intent: &ai_tool_broker::web_policy::browser::reviewed::workbench::ContextIntent, now| {
            policy
                .approve(intent.request(), now, now + 100)
                .map_err(|_| io::Error::other("approval failed"))
        };
    let p = [9; 32];
    let select = ContextSelection::Fragment(0);
    assert!(model.preview_context(&b, rev, select, p, 1, 100).is_err());
    let first = model.preview_context(&a, rev, select, p, 1, 100)?;
    let payload = model.consume_context(&a, rev, &first, p, &policy, grant(&first, 2)?, 2)?;
    assert_eq!(digest(&payload), first.payload_sha256());
    assert_eq!(payload.len(), first.bytes());
    let v: serde_json::Value = serde_json::from_slice(&payload)?;
    assert_eq!(v["source"]["text"], "café");
    assert_eq!(v["confidentiality"], "local_only");
    assert_eq!(v["network_authorized"], false);
    assert_eq!(v["provider_export_authorized"], false);
    assert!(
        model
            .consume_context(&a, rev, &first, p, &policy, grant(&first, 3)?, 3)
            .is_err()
    );
    let old = model.preview_context(&a, rev, select, p, 4, 100)?;
    let new = model.preview_context(
        &a,
        rev,
        ContextSelection::Lines { start: 1, count: 1 },
        p,
        5,
        100,
    )?;
    assert_ne!(old.request(), new.request());
    assert!(
        model
            .consume_context(&a, rev, &old, p, &policy, grant(&old, 6)?, 6)
            .is_err()
    );
    let wrong = model.preview_context(&a, rev, select, p, 7, 100)?;
    assert!(
        model
            .consume_context(&a, rev, &wrong, [8; 32], &policy, grant(&wrong, 8)?, 8)
            .is_err()
    );
    let expired = model.preview_context(&a, rev, select, p, 9, 1)?;
    assert!(
        model
            .consume_context(&a, rev, &expired, p, &policy, grant(&expired, 10)?, 10)
            .is_err()
    );
    let revoked = model.preview_context(&a, rev, select, p, 11, 100)?;
    model.cancel_context(&a, rev)?;
    assert!(
        model
            .consume_context(&a, rev, &revoked, p, &policy, grant(&revoked, 12)?, 12)
            .is_err()
    );
    let denied = model.preview_context(&a, rev, select, p, 13, 100)?;
    assert!(
        model
            .consume_context(
                &a,
                rev,
                &denied,
                p,
                &Policy::default(),
                grant(&denied, 14)?,
                14
            )
            .is_err()
    );
    let closed = model.preview_context(&a, rev, select, p, 15, 100)?;
    let rev2 = model.close(&a, rev)?;
    assert!(
        model
            .consume_context(&a, rev2, &closed, p, &policy, grant(&closed, 16)?, 16)
            .is_err()
    );
    Ok(())
}

#[test]
fn loopback_history_and_static_frames_keep_origin_and_revision()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_tool_broker::web_policy::browser::local_view::{Document, Panel, RenderKind};
    let scope = scope("alpha")?;
    let make = |text: &str| -> Result<Panel, io::Error> {
        let doc = Document::reviewed(
            "index.html".into(),
            RenderKind::CodeSource,
            text.as_bytes().to_vec(),
            digest(text.as_bytes()),
        )
        .map_err(|e| io::Error::other(e.code()))?;
        Panel::load(vec![doc]).map_err(|e| io::Error::other(e.code()))
    };
    let mut model = Workbench::new(scope.clone());
    let rev = model.import_loopback(&scope, 0, make("<p>one</p>")?, 8080, 42, 100)?;
    assert_eq!(
        model.view(&scope, rev)?["origin"]["url"],
        "http://127.0.0.1:8080/index.html"
    );
    assert_eq!(
        model.excerpt(&scope, rev, 1, 1)?["type"],
        "imported_loopback_excerpt"
    );
    assert_eq!(
        model.preview_frame(&scope, rev, 1)?["type"],
        "inert_local_source"
    );
    assert_eq!(model.static_frame(&scope, rev)?["source"], "<p>one</p>");
    assert!(
        model
            .reload_loopback(&scope, rev, make("<p>two</p>")?, 8080, 43, 100)
            .is_err()
    );
    assert_eq!(model.revision(), rev);
    let next = model.reload_loopback(&scope, rev, make("<p>two</p>")?, 8080, 42, 100)?;
    assert!(model.preview_frame(&scope, rev, 1).is_err());
    assert_eq!(model.static_frame(&scope, next)?["source"], "<p>two</p>");
    let other = model.import_local(
        &scope,
        next,
        "index.html",
        RenderKind::CodeSource,
        b"<p>local</p>",
        &hex(b"<p>local</p>"),
    )?;
    let back = model.back(&scope, other)?;
    assert_eq!(model.view(&scope, back)?["origin"]["pid"], 42);
    Ok(())
}

#[test]
fn isolated_html_frame_is_exact_offline_and_separate_from_static_renderer()
-> Result<(), Box<dyn std::error::Error>> {
    use ai_tool_broker::web_policy::browser::local_view::RenderKind;
    let a = scope("alpha")?;
    let b = scope("beta")?;
    let mut model = Workbench::new(a.clone());
    let text = "<html><script>document.title='demo';</script></html>";
    let bytes = serde_json::to_vec(&json!({
        "schema":1,"type":"reviewed_remote_html_source","trust":"untrusted_data","media":"text/html",
        "url":"https://example.com/a","sha256":hex(text.as_bytes()),"text":text,
        "body_bytes":text.len(),"http_bytes":text.len()+120,"transport_evidence":"1".repeat(64),
        "extraction":{"status":"unsupported_markup","more":false,"runs":[]}
    }))?;
    let rev = model.import_page(&a, 0, &bytes, &hex(&bytes))?;
    assert!(model.static_frame(&a, rev).is_err());
    let frame = model.isolated_html_frame(&a, rev)?;
    assert_eq!(frame["type"], "reviewed_offline_html");
    assert_eq!(frame["source"], text);
    assert_eq!(frame["sha256"], hex(text.as_bytes()));
    assert_eq!(frame["origin"]["authenticity"], "not_authenticated");
    assert_eq!(frame["network_authorized"], false);
    assert_eq!(frame["host_execution_authorized"], false);
    assert!(model.isolated_html_frame(&b, rev).is_err());
    let local = model.import_local(
        &a,
        rev,
        "index.htm",
        RenderKind::CodeSource,
        text.as_bytes(),
        &hex(text.as_bytes()),
    )?;
    assert!(model.isolated_html_frame(&a, rev).is_err());
    assert_eq!(model.isolated_html_frame(&a, local)?["path"], "index.htm");
    let plain = model.import_local(
        &a,
        local,
        "index.html",
        RenderKind::Text,
        b"text",
        &hex(b"text"),
    )?;
    assert!(model.isolated_html_frame(&a, plain).is_err());
    Ok(())
}
