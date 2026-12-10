use ai_tool_broker::web_policy::browser::local_view::{Document, Error, Panel, RenderKind, digest};
use std::io;

fn doc(path: &str, body: &str) -> Result<Document, Error> {
    Document::reviewed(
        path.to_owned(),
        RenderKind::CodeSource,
        body.as_bytes().to_vec(),
        digest(body.as_bytes()),
    )
}

fn check<T>(res: Result<T, Error>) -> io::Result<T> {
    res.map_err(|e| io::Error::other(e.code()))
}

#[test]
fn navigates_local_tabs_and_drops_forward_history_on_new_document() -> io::Result<()> {
    let mut panel = check(Panel::load(vec![
        check(doc("index.html", "<script>can_not_run()</script>"))?,
        check(doc("site.css", "body {}"))?,
        check(doc("notes.md", "text"))?,
    ]))?;
    let a = check(panel.open("index.html"))?;
    let b = check(panel.open("notes.md"))?;
    check(panel.navigate(a, "site.css"))?;
    check(panel.back(a))?;
    assert_eq!(
        check(panel.page(a, 1, 1))?.lines[0].text,
        "<script>can_not_run()</script>"
    );
    assert_eq!(
        panel.navigate(a, "https://example.com/"),
        Err(Error::UnknownDocument)
    );
    check(panel.forward(a))?;
    check(panel.back(a))?;
    check(panel.navigate(a, "notes.md"))?;
    assert_eq!(panel.forward(a), Err(Error::HistoryBoundary));
    check(panel.select(a))?;
    check(panel.close(a))?;
    assert_eq!(panel.views().find(|t| t.active).map(|t| t.id), Some(b));
    let c = check(panel.open("index.html"))?;
    assert!(c > b);
    assert_eq!(panel.back(a), Err(Error::UnknownTab));
    Ok(())
}

#[test]
fn limits_tabs_history_and_inert_output() -> io::Result<()> {
    let body = format!("one\ntwo\u{202e}abc\rvisible\n{}", "á".repeat(300));
    let mut panel = check(Panel::load(vec![
        check(doc("a.txt", &body))?,
        check(doc("b.txt", "two"))?,
    ]))?;
    let id = check(panel.open("a.txt"))?;
    let page = check(panel.page(id, 2, 2))?;
    assert_eq!(page.total_lines, 3);
    assert_eq!(page.lines[0].text, "two\\u{202e}abc\\rvisible");
    assert!(page.lines[1].clipped);
    assert_eq!(page.lines[1].text.chars().count(), 256);
    assert_eq!(check(panel.find(id, "visible"))?.lines, [2]);
    assert!(matches!(panel.page(id, 0, 1), Err(Error::InvalidRange)));
    for i in 0..80 {
        check(panel.navigate(id, if i % 2 == 0 { "b.txt" } else { "a.txt" }))?;
    }
    for _ in 0..63 {
        check(panel.back(id))?;
    }
    assert_eq!(panel.back(id), Err(Error::HistoryBoundary));
    for _ in 0..15 {
        check(panel.open("b.txt"))?;
    }
    assert_eq!(panel.open("b.txt"), Err(Error::Limit));
    Ok(())
}

#[test]
fn rejects_aliases_mismatched_hash_and_harmful_controls() -> io::Result<()> {
    let bad = Document::reviewed(
        "page.txt".to_owned(),
        RenderKind::Text,
        b"wrong".to_vec(),
        digest(b"right"),
    );
    assert!(matches!(bad, Err(Error::Integrity)));
    assert!(matches!(
        doc("page.txt", "\u{1b}[3J"),
        Err(Error::InvalidDocument)
    ));
    assert!(matches!(
        doc("../page.txt", "outside"),
        Err(Error::InvalidDocument)
    ));
    assert!(matches!(
        doc("AUX.txt", "device"),
        Err(Error::InvalidDocument)
    ));
    for paths in [
        ["Src/a.txt", "src/b.txt"],
        ["x", "X/y.txt"],
        ["A.txt", "a.txt"],
    ] {
        assert!(matches!(
            Panel::load(vec![check(doc(paths[0], "a"))?, check(doc(paths[1], "b"))?]),
            Err(Error::DuplicatePath)
        ));
    }
    Ok(())
}
