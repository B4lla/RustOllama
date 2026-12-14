#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    Language, LspClient, LspPosition, LspReply, LspState, TokenKind, byte_to_position, digest,
    highlight, language_for_path, position_to_byte, read_lsp_frame, write_lsp_frame,
};
use serde_json::json;
use std::io::Cursor;

#[test]
fn syntax_offsets_are_utf8_exact_and_comments_win() {
    let text = "fn café() { let x = \"//\"; /* nested /* ok */ */ }";
    let out = highlight(Language::Rust, text, &digest(text.as_bytes())).unwrap();
    let spans: Vec<_> = out
        .spans
        .iter()
        .map(|s| (&text[s.start..s.end], s.kind))
        .collect();
    assert!(spans.contains(&("fn", TokenKind::Keyword)));
    assert!(spans.contains(&("\"//\"", TokenKind::String)));
    assert!(spans.contains(&("/* nested /* ok */ */", TokenKind::Comment)));
    assert!(out.spans.windows(2).all(|s| s[0].end <= s[1].start));
}

#[test]
fn syntax_multiple_languages_and_plain() {
    for (path, text, token) in [
        ("x.py", "def f(): # note", "def"),
        ("x.ts", "const x = 1", "const"),
        ("x.sql", "SELECT a FROM t", "SELECT"),
        ("x.json", "true", "true"),
        ("x.sh", "if true", "if"),
    ] {
        let h = highlight(language_for_path(path), text, &digest(text.as_bytes())).unwrap();
        assert!(h.spans.iter().any(|s| &text[s.start..s.end] == token));
    }
    assert!(
        highlight(Language::Plain, "fn", &digest(b"fn"))
            .unwrap()
            .spans
            .is_empty()
    );
    assert!(highlight(Language::Rust, "fn", &digest(b"old")).is_err());
}

#[test]
fn syntax_span_limit_is_explicit() {
    let text = "+".repeat(40000);
    let h = highlight(Language::Rust, &text, &digest(text.as_bytes())).unwrap();
    assert!(h.truncated);
    assert_eq!(h.spans.len(), 32768);
}

#[test]
fn utf16_positions_and_crlf() {
    let t = "a😀\r\né\n";
    assert_eq!(
        byte_to_position(t, 5).unwrap(),
        LspPosition {
            line: 0,
            character: 3
        }
    );
    assert_eq!(
        position_to_byte(
            t,
            LspPosition {
                line: 0,
                character: 3
            }
        )
        .unwrap(),
        5
    );
    assert!(
        position_to_byte(
            t,
            LspPosition {
                line: 0,
                character: 2
            }
        )
        .is_err()
    );
    assert!(byte_to_position(t, 6).is_err());
    assert_eq!(
        position_to_byte(
            t,
            LspPosition {
                line: 2,
                character: 0
            }
        )
        .unwrap(),
        t.len()
    );
    assert!(
        position_to_byte(
            t,
            LspPosition {
                line: 3,
                character: 0
            }
        )
        .is_err()
    );
}

#[test]
fn framing_roundtrips_multiple_messages() {
    let mut bytes = Vec::new();
    let a = json!({"jsonrpc":"2.0","method":"x","params":{"text":"é"}});
    let b = json!({"jsonrpc":"2.0","id":1,"result":null});
    write_lsp_frame(&mut bytes, &a).unwrap();
    write_lsp_frame(&mut bytes, &b).unwrap();
    let mut cursor = Cursor::new(bytes);
    assert_eq!(read_lsp_frame(&mut cursor).unwrap(), a);
    assert_eq!(read_lsp_frame(&mut cursor).unwrap(), b);
}

#[test]
fn malformed_frames_rejected() {
    for bytes in [
        b"Content-Length: 1\r\nContent-Length: 1\r\n\r\n{}".as_slice(),
        b"Content-Length: 999999999\r\n\r\n",
        b"Content-Length: 2\r\n\r\n{}",
        b"Content-Length: 20\r\n\r\n{}",
    ] {
        assert!(read_lsp_frame(&mut Cursor::new(bytes)).is_err());
    }
}

fn ready() -> LspClient {
    let mut c = LspClient::default();
    let init = c.initialize("file:///fixture").unwrap();
    let r = c
        .receive(
            json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":{
        "textDocumentSync":{"openClose":true,"change":1},"completionProvider":{},
        "definitionProvider":true,"hoverProvider":true}}}),
        )
        .unwrap();
    assert_eq!(r, LspReply::Initialized);
    assert_eq!(c.initialized().unwrap()["method"], "initialized");
    c
}

#[test]
fn lsp_lifecycle_and_current_version_reply() {
    let mut c = ready();
    let uri = "file:///fixture/a.rs";
    let open = c.open(uri, "rust", "a😀".into()).unwrap();
    assert_eq!(open["params"]["textDocument"]["version"], 1);
    let request = c
        .query("textDocument/completion", uri, &digest("a😀".as_bytes()), 5)
        .unwrap();
    assert_eq!(request["params"]["position"]["character"], 3);
    let reply = c
        .receive(json!({"jsonrpc":"2.0","id":request["id"],"result":[]}))
        .unwrap();
    assert!(matches!(reply, LspReply::Result { version: 1, .. }));
    c.close(uri).unwrap();
    let shutdown = c.shutdown().unwrap();
    assert_eq!(
        c.receive(json!({"jsonrpc":"2.0","id":shutdown["id"],"result":null}))
            .unwrap(),
        LspReply::Shutdown
    );
    assert_eq!(c.state(), LspState::Stopped);
    assert_eq!(c.exit().unwrap()["method"], "exit");
}

#[test]
fn stale_requests_diagnostics_and_cancellation() {
    let mut c = ready();
    let uri = "file:///fixture/a.rs";
    c.open(uri, "rust", "a".into()).unwrap();
    let q = c
        .query("textDocument/hover", uri, &digest(b"a"), 0)
        .unwrap();
    assert!(c.change(uri, &digest(b"wrong"), "b".into()).is_err());
    c.change(uri, &digest(b"a"), "b".into()).unwrap();
    assert!(matches!(
        c.receive(json!({"jsonrpc":"2.0","id":q["id"],"result":null}))
            .unwrap(),
        LspReply::Stale { .. }
    ));
    for version in [json!(1), json!(null)] {
        assert_eq!(
            c.receive(
                json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{
            "uri":uri,"version":version,"diagnostics":[]}})
            )
            .unwrap(),
            LspReply::IgnoredNotification
        );
    }
    assert!(matches!(
        c.receive(
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{
        "uri":uri,"version":2,"diagnostics":[]}})
        )
        .unwrap(),
        LspReply::Diagnostics { version: 2, .. }
    ));
    let q = c
        .query("textDocument/definition", uri, &digest(b"b"), 0)
        .unwrap();
    let id = q["id"].as_u64().unwrap();
    c.cancel(id).unwrap();
    assert!(matches!(
        c.receive(json!({"jsonrpc":"2.0","id":id,"result":null}))
            .unwrap(),
        LspReply::Stale { .. }
    ));
}

#[test]
fn unsupported_server_requests_never_authorize_writes() {
    let mut c = ready();
    let response = c
        .receive(json!({"jsonrpc":"2.0","id":"server","method":"workspace/applyEdit","params":{}}))
        .unwrap();
    assert!(matches!(response, LspReply::RejectServerRequest { .. }));
    assert!(
        c.query(
            "workspace/executeCommand",
            "file:///fixture/a",
            &digest(b""),
            0
        )
        .is_err()
    );
    c.fail();
    assert_eq!(c.state(), LspState::Failed);
}

#[test]
fn unsupported_sync_and_encoding_are_explicit() {
    let mut c = LspClient::default();
    let init = c.initialize("file:///fixture").unwrap();
    c.receive(
        json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":{"textDocumentSync":2}}}),
    )
    .unwrap();
    c.initialized().unwrap();
    assert!(c.open("file:///fixture/a", "rust", "a".into()).is_err());
    let mut c = LspClient::default();
    let init = c.initialize("file:///fixture").unwrap();
    assert!(c.receive(json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":{"positionEncoding":"utf-8"}}})).is_err());
    assert_eq!(c.state(), LspState::Failed);
}

#[test]
fn reopen_cannot_reuse_old_document_version() {
    let mut c = ready();
    let uri = "file:///fixture/a.rs";
    let first = c.open(uri, "rust", "a".into()).unwrap();
    let q = c
        .query("textDocument/hover", uri, &digest(b"a"), 0)
        .unwrap();
    c.close(uri).unwrap();
    let second = c.open(uri, "rust", "a".into()).unwrap();
    assert_ne!(
        first["params"]["textDocument"]["version"],
        second["params"]["textDocument"]["version"]
    );
    assert!(matches!(
        c.receive(json!({"jsonrpc":"2.0","id":q["id"],"result":null}))
            .unwrap(),
        LspReply::Stale { .. }
    ));
    assert_eq!(
        c.receive(
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{
        "uri":uri,"version":first["params"]["textDocument"]["version"],"diagnostics":[]}})
        )
        .unwrap(),
        LspReply::IgnoredNotification
    );
}

#[test]
fn initialize_notification_is_required_before_open_and_only_once() {
    let mut c = LspClient::default();
    let init = c.initialize("file:///fixture").unwrap();
    c.receive(
        json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":{"textDocumentSync":1}}}),
    )
    .unwrap();
    assert_eq!(c.state(), LspState::AwaitingInitialized);
    assert!(c.open("file:///fixture/a", "rust", "a".into()).is_err());
    c.initialized().unwrap();
    assert!(c.initialized().is_err());
    c.open("file:///fixture/a", "rust", "a".into()).unwrap();
}

#[test]
fn positions_support_all_lsp_line_endings() {
    let text = "a\rb\r\nc\n";
    for (offset, line, character) in [
        (0, 0, 0),
        (1, 0, 1),
        (2, 1, 0),
        (3, 1, 1),
        (5, 2, 0),
        (6, 2, 1),
        (7, 3, 0),
    ] {
        let p = LspPosition { line, character };
        assert_eq!(byte_to_position(text, offset).unwrap(), p);
        assert_eq!(position_to_byte(text, p).unwrap(), offset);
    }
    assert!(byte_to_position(text, 4).is_err());
}
