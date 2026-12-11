#![cfg(feature = "syntax-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Admission, Label, SourceRef, Target, content_hash};
use ai_context_engine::{Scope, structural_retrieval::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn reference(name: &str, text: &str) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(text.as_bytes()),
    }
}
fn grant<'a>(s: &'a Scope, r: &'a SourceRef) -> Grant<'a> {
    Grant {
        scope: s,
        source: r,
        admission: Admission::ApprovedLocalText,
    }
}
fn limits() -> Limits {
    Limits {
        input_bytes: 8192,
        nodes: 4096,
        symbols: 64,
    }
}
fn catalog(s: &Scope) -> Catalog {
    Catalog::new(
        s.clone(),
        CatalogLimits {
            files: 8,
            symbols: 128,
        },
    )
    .unwrap()
}
#[test]
fn rust_python_js_ts_tsx_declarations_and_exact_ranges() {
    let s = scope("chat");
    for (name, text, expected, lang) in [
        (
            "a.rs",
            "struct Item;\nfn hello() {}",
            "hello",
            Language::Rust,
        ),
        (
            "a.py",
            "class Item:\n    def hello(self):\n        return 1\n",
            "hello",
            Language::Python,
        ),
        (
            "a.js",
            "const hello = () => 1;",
            "hello",
            Language::JavaScript,
        ),
        (
            "a.ts",
            "interface Item { value: number }\nfunction hello(): number { return 1; }",
            "hello",
            Language::TypeScript,
        ),
        (
            "a.tsx",
            "function hello() { return <div/>; }",
            "hello",
            Language::Tsx,
        ),
    ] {
        let r = reference(name, text);
        let g = grant(&s, &r);
        let a = analyze(&s, &r, &g, text, limits(), || false).unwrap();
        assert_eq!(a.language(), lang);
        assert!(!a.partial());
        let symbol = a
            .symbols(&g)
            .unwrap()
            .iter()
            .find(|x| x.name() == expected)
            .unwrap();
        assert_eq!(&text[symbol.name_bytes()], expected);
        assert!(text[symbol.bytes()].contains(expected));
    }
}
#[test]
fn partial_syntax_never_claims_full_coverage() {
    let s = scope("chat");
    let text = "fn good() {}\nfn broken(";
    let r = reference("a.rs", text);
    let g = grant(&s, &r);
    let a = analyze(&s, &r, &g, text, limits(), || false).unwrap();
    assert!(a.partial());
    assert!(a.symbols(&g).unwrap().iter().any(|x| x.name() == "good"));
}
#[test]
fn denied_hash_caps_cancellation_and_unsupported() {
    let s = scope("chat");
    let text = "fn good() {}";
    let r = reference("a.rs", text);
    let mut g = grant(&s, &r);
    g.admission = Admission::Sensitive;
    assert_eq!(
        analyze(&s, &r, &g, text, limits(), || false).err(),
        Some(Error::Denied)
    );
    let g = grant(&s, &r);
    assert_eq!(
        analyze(&s, &r, &g, "changed", limits(), || false).err(),
        Some(Error::Stale)
    );
    assert_eq!(
        analyze(
            &s,
            &r,
            &g,
            text,
            Limits {
                input_bytes: 1,
                ..limits()
            },
            || false
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        analyze(
            &s,
            &r,
            &g,
            text,
            Limits {
                nodes: 1,
                ..limits()
            },
            || false
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        analyze(&s, &r, &g, text, limits(), || true).err(),
        Some(Error::Cancelled)
    );
    let t = reference("a.txt", text);
    assert_eq!(
        analyze(&s, &t, &grant(&s, &t), text, limits(), || false).err(),
        Some(Error::Unsupported)
    );
}
#[test]
fn catalog_search_authority_exact_materialization_and_line_bridge() {
    let s = scope("chat");
    let mut c = catalog(&s);
    let text = "fn hello() {}\n";
    let r = reference("a.rs", text);
    let a = analyze(&s, &r, &grant(&s, &r), text, limits(), || false).unwrap();
    c.replace(&s, 0, None, &grant(&s, &r), a).unwrap();
    let hidden = reference("secret.rs", text);
    let a = analyze(&s, &hidden, &grant(&s, &hidden), text, limits(), || false).unwrap();
    c.replace(&s, 1, None, &grant(&s, &hidden), a).unwrap();
    let sel = c
        .search(
            &s,
            2,
            &[grant(&s, &r)],
            "hel",
            Match::Prefix,
            8,
            128,
            || false,
        )
        .unwrap();
    assert_eq!(sel.hits().len(), 1);
    assert_eq!(sel.hits()[0].source(), &r);
    assert_eq!(
        sel.hits()[0].target(),
        Target::Lines {
            source: r.clone(),
            first: 1,
            last: 1
        }
    );
    assert_eq!(
        c.materialize(&s, &grant(&s, &r), &sel, 0, text, 128)
            .unwrap(),
        "fn hello() {}"
    );
    assert_eq!(
        c.materialize(&s, &grant(&s, &hidden), &sel, 0, text, 128),
        Err(Error::Stale)
    );
    assert!(
        c.search(&s, 2, &[], "hello", Match::Exact, 8, 128, || false)
            .unwrap()
            .hits()
            .is_empty()
    );
}
#[test]
fn replacement_and_withdraw_invalidate_existing_selections() {
    let s = scope("chat");
    let mut c = catalog(&s);
    let old = reference("a.rs", "fn hello() {}");
    let a = analyze(
        &s,
        &old,
        &grant(&s, &old),
        "fn hello() {}",
        limits(),
        || false,
    )
    .unwrap();
    c.replace(&s, 0, None, &grant(&s, &old), a).unwrap();
    let sel = c
        .search(
            &s,
            1,
            &[grant(&s, &old)],
            "hello",
            Match::Exact,
            8,
            128,
            || false,
        )
        .unwrap();
    let new = reference("a.rs", "fn updated() {}");
    let a = analyze(
        &s,
        &new,
        &grant(&s, &new),
        "fn updated() {}",
        limits(),
        || false,
    )
    .unwrap();
    c.replace(&s, 1, Some(&old), &grant(&s, &new), a).unwrap();
    assert_eq!(
        c.materialize(&s, &grant(&s, &old), &sel, 0, "fn hello() {}", 128),
        Err(Error::Stale)
    );
    assert_eq!(c.withdraw(&s, 2, &[old]), Err(Error::Stale));
    assert_eq!(c.withdraw(&s, 2, &[new]), Ok(3));
    assert!(c.inventory(&s, 3).unwrap().is_empty());
}
#[test]
fn oversized_symbols_are_omitted_not_silently_truncated() {
    let s = scope("chat");
    let mut c = catalog(&s);
    let text = "fn hello() {}";
    let r = reference("a.rs", text);
    let a = analyze(&s, &r, &grant(&s, &r), text, limits(), || false).unwrap();
    c.replace(&s, 0, None, &grant(&s, &r), a).unwrap();
    let sel = c
        .search(&s, 1, &[grant(&s, &r)], "hello", Match::Exact, 1, 2, || {
            false
        })
        .unwrap();
    assert_eq!(sel.omitted(), 1);
    assert_eq!(sel.bytes(), 0);
}
