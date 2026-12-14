#![cfg(all(windows, feature = "browser-session-lab"))]
use ai_ipc::browser::{self, Code, Operation, Request};
use std::io::Cursor;
#[test]
fn owned_browser_import_revision_and_detach() -> Result<(), Box<dyn std::error::Error>> {
    let attach = Request {
        version: browser::VERSION,
        sequence: 1,
        operation: Operation::Attach as i32,
        session: "owned-session".into(),
        ..Default::default()
    };
    let req = |seq, rev, op: Operation| Request {
        version: browser::VERSION,
        sequence: seq,
        revision: rev,
        operation: op as i32,
        handle: 1,
        ..Default::default()
    };
    let mut import = req(2, 0, Operation::ImportLocal);
    import.relative_path = "source.txt".into();
    import.render_kind = "text".into();
    import.receipt = b"hello".to_vec();
    import.sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".into();
    let mut page = req(4, 1, Operation::Page);
    page.start = 1;
    page.count = 1;
    let mut input = Vec::new();
    for request in [
        attach,
        import,
        req(3, 0, Operation::OpenTab),
        page,
        req(5, 1, Operation::Close),
    ] {
        browser::write_owned_request(&mut input, &request)?;
    }
    let mut output = Vec::new();
    ai_daemon::browser_owned::run(Cursor::new(input), &mut output)?;
    let mut reader = Cursor::new(output);
    for (seq, code, rev) in [
        (1, Code::Ok, 0),
        (2, Code::Ok, 1),
        (3, Code::Unavailable, 0),
        (4, Code::Ok, 1),
        (5, Code::Ok, 1),
    ] {
        let reply = browser::read_owned_reply(&mut reader, seq)?;
        assert_eq!((reply.code, reply.revision), (code as i32, rev));
        if seq == 4 {
            let value: serde_json::Value = serde_json::from_slice(&reply.data)?;
            assert_eq!(value["lines"][0]["text"], "hello");
        }
    }
    assert_eq!(reader.position(), reader.get_ref().len() as u64);
    Ok(())
}

#[test]
fn owned_review_denied_without_helper_and_after_revocation()
-> Result<(), Box<dyn std::error::Error>> {
    let attach = Request {
        version: browser::VERSION,
        sequence: 1,
        operation: Operation::Attach as i32,
        session: "owned-session".into(),
        ..Default::default()
    };
    let req = |seq, rev, op: Operation| Request {
        version: browser::VERSION,
        sequence: seq,
        revision: rev,
        operation: op as i32,
        handle: 1,
        ..Default::default()
    };
    let mut import = req(2, 0, Operation::ImportLocal);
    import.relative_path = "source.txt".into();
    import.render_kind = "text".into();
    import.receipt = b"hello".to_vec();
    import.sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".into();
    let mut review = req(3, 1, Operation::ReviewLines);
    review.start = 1;
    review.count = 1;
    let mut replay = review.clone();
    replay.sequence = 6;
    let mut input = Vec::new();
    for request in [
        attach,
        import,
        review,
        req(4, 1, Operation::DisableContext),
        req(5, 1, Operation::ContextInventory),
        replay,
        req(7, 1, Operation::Close),
    ] {
        browser::write_owned_request(&mut input, &request)?;
    }
    let mut output = Vec::new();
    ai_daemon::browser_owned::run(Cursor::new(input), &mut output)?;
    let mut reader = Cursor::new(output);
    for (seq, code) in [
        (1, Code::Ok),
        (2, Code::Ok),
        (3, Code::Unavailable),
        (4, Code::Ok),
        (5, Code::Ok),
        (6, Code::Unavailable),
        (7, Code::Ok),
    ] {
        let reply = browser::read_owned_reply(&mut reader, seq)?;
        assert_eq!(reply.code, code as i32);
        if seq == 5 {
            let value: serde_json::Value = serde_json::from_slice(&reply.data)?;
            assert_eq!(value["items"].as_array().map(Vec::len), Some(0));
            assert_eq!(value["provider_export_authorized"], false);
        }
    }
    Ok(())
}
