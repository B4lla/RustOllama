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

#[test]
fn searches_catalog_in_stable_order_with_one_global_limit() -> io::Result<()> {
    let repeated = "match\n".repeat(40);
    let mut panel = check(Panel::load(vec![
        check(doc("a.txt", "skip\nmatch"))?,
        check(doc("b.txt", &repeated))?,
    ]))?;
    let tab = check(panel.open("a.txt"))?;
    let found = check(panel.find_all("match"))?;
    assert_eq!(found.hits.len(), 32);
    assert!(found.more);
    assert_eq!((found.hits[0].path, found.hits[0].line), ("a.txt", 2));
    assert_eq!(found.hits[0].sha256, digest(b"skip\nmatch"));
    assert_eq!((found.hits[31].path, found.hits[31].line), ("b.txt", 31));
    assert_eq!(panel.views().find(|t| t.active).map(|t| t.id), Some(tab));
    assert!(matches!(panel.find_all("  "), Err(Error::InvalidQuery)));
    assert!(check(panel.find_all("absent"))?.hits.is_empty());
    Ok(())
}

#[test]
fn extracts_exact_reviewed_bytes_and_rejects_stale_or_clipped_selection() -> io::Result<()> {
    let body = "uno\r\ná🦀\nfin\n";
    let large = "x".repeat(8193);
    let mut panel = check(Panel::load(vec![
        check(doc("a.txt", body))?,
        check(doc("b.txt", &large))?,
    ]))?;
    let tab = check(panel.open("a.txt"))?;
    let hash = digest(body.as_bytes());
    let excerpt = check(panel.excerpt(tab, "a.txt", hash, 2, 2))?;
    assert_eq!(excerpt.text, "á🦀\nfin\n");
    assert_eq!(excerpt.start_byte, 5);
    assert_eq!(excerpt.end_byte, body.len());
    assert_eq!(excerpt.excerpt_sha256, digest(excerpt.text.as_bytes()));
    assert_eq!(excerpt.document_sha256, hash);
    assert_eq!(
        check(panel.excerpt(tab, "a.txt", hash, 3, 2))?.text,
        "fin\n"
    );
    assert!(matches!(
        panel.excerpt(tab, "a.txt", hash, 4, 1),
        Err(Error::InvalidRange)
    ));
    assert!(matches!(
        panel.excerpt(tab, "a.txt", hash, 3, 3),
        Err(Error::InvalidRange)
    ));
    assert!(matches!(
        panel.excerpt(tab, "a.txt", hash, usize::MAX, 2),
        Err(Error::InvalidRange)
    ));
    check(panel.navigate(tab, "b.txt"))?;
    assert!(matches!(
        panel.excerpt(tab, "a.txt", hash, 1, 1),
        Err(Error::Integrity)
    ));
    assert!(matches!(
        panel.excerpt(tab, "b.txt", digest(large.as_bytes()), 1, 1),
        Err(Error::Limit)
    ));
    check(panel.close(tab))?;
    assert!(matches!(
        panel.excerpt(tab, "a.txt", hash, 1, 1),
        Err(Error::UnknownTab)
    ));
    Ok(())
}

#[test]
fn refresh_preserves_history_and_rejects_changed_catalog() -> io::Result<()> {
    let bundle = || Panel::load(vec![doc("a.txt", "a")?, doc("b.txt", "b")?]);
    let mut panel = check(bundle())?;
    let a = check(panel.open("a.txt"))?;
    let b = check(panel.open("b.txt"))?;
    check(panel.navigate(a, "b.txt"))?;
    check(panel.back(a))?;
    check(panel.verify_selection(a, "a.txt", digest(b"a")))?;
    assert_eq!(
        panel.verify_selection(a, "b.txt", digest(b"b")),
        Err(Error::Integrity)
    );
    assert_eq!(
        panel.verify_selection(99, "a.txt", digest(b"a")),
        Err(Error::UnknownTab)
    );
    check(panel.reload_from(check(bundle())?))?;
    assert_eq!(panel.views().find(|t| t.active).map(|t| t.id), Some(b));
    assert!(
        panel
            .views()
            .find(|t| t.id == a)
            .is_some_and(|t| t.can_forward)
    );
    check(panel.forward(a))?;
    assert_eq!(check(panel.page(a, 1, 1))?.path, "b.txt");
    let changed = check(Panel::load(vec![
        check(doc("a.txt", "a"))?,
        check(doc("b.txt", "changed"))?,
    ]))?;
    assert_eq!(panel.reload_from(changed), Err(Error::Integrity));
    assert_eq!(check(panel.page(a, 1, 1))?.lines[0].text, "b");
    Ok(())
}

#[test]
fn static_source_requires_exact_reviewed_html_and_bounds() -> io::Result<()> {
    let html = "<article><h1>Title</h1></article>";
    let large = "x".repeat(32769);
    let mut panel = check(Panel::load(vec![
        check(doc("visual.html", html))?,
        check(doc("source.js", "alert(1)"))?,
        check(doc("large.html", &large))?,
    ]))?;
    let tab = check(panel.open("visual.html"))?;
    assert_eq!(
        check(panel.static_source(tab, "visual.html", digest(html.as_bytes())))?,
        html
    );
    assert_eq!(
        panel.static_source(tab, "visual.html", digest(b"other")),
        Err(Error::Integrity)
    );
    check(panel.navigate(tab, "source.js"))?;
    assert_eq!(
        panel.static_source(tab, "source.js", digest(b"alert(1)")),
        Err(Error::InvalidDocument)
    );
    check(panel.navigate(tab, "large.html"))?;
    assert_eq!(
        panel.static_source(tab, "large.html", digest(large.as_bytes())),
        Err(Error::Limit)
    );
    Ok(())
}
