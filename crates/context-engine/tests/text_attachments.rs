#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    self, Admission, Index, Label, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::{Scope, text_attachments::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};

fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn source(name: &str, data: &[u8]) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(data),
    }
}
fn grant<'a>(s: &'a Scope, r: &'a SourceRef) -> Grant<'a> {
    Grant {
        scope: s,
        revision: 9,
        original: r,
        admission: Admission::ApprovedLocalText,
    }
}
fn limits() -> Limits {
    Limits {
        input_bytes: 4096,
        output_bytes: 4096,
    }
}
fn utf16(s: &str, le: bool) -> Vec<u8> {
    let mut v = if le {
        vec![0xff, 0xfe]
    } else {
        vec![0xfe, 0xff]
    };
    for u in s.encode_utf16() {
        v.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
    }
    v
}
fn idx(s: &Scope) -> Index {
    Index::new(
        s.clone(),
        retrieval::Limits {
            source_bytes: 256,
            index_bytes: 1024,
            chunk_bytes: 64,
            chunk_lines: 1,
            sources: 10,
            chunks: 32,
        },
    )
    .unwrap()
}
#[test]
fn utf16_both_endiannesses_and_bom_utf8_preserve_lineage() {
    let s = scope("chat");
    let text = "uno\r\nα🦀\nfin";
    let bom = [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat();
    for (bytes, enc) in [
        (utf16(text, true), Encoding::Utf16Le),
        (utf16(text, false), Encoding::Utf16Be),
        (bom, Encoding::Utf8Bom),
    ] {
        let r = source("docs/file.txt", &bytes);
        let g = grant(&s, &r);
        let item = ingest(&s, 9, &r, &g, &bytes[..], limits(), || false).unwrap();
        let m = item.lineage(&g).unwrap();
        assert_eq!(m.encoding, enc);
        assert_eq!(m.original, r);
        assert_eq!(m.derivative.hash, content_hash(text.as_bytes()));
        assert_ne!(m.original.hash, m.derivative.hash);
        assert_eq!(item.preview(&g, 2, 2, 32).unwrap(), "α🦀\n");
    }
}
#[test]
fn plain_utf8_keeps_original_hash_and_crlf() {
    let s = scope("chat");
    let data = b"one\r\ntwo\n";
    let r = source("a.log", data);
    let g = grant(&s, &r);
    let item = ingest(&s, 9, &r, &g, &data[..], limits(), || false).unwrap();
    assert_eq!(item.lineage(&g).unwrap().derivative, r);
    assert_eq!(item.lineage(&g).unwrap().kind, Kind::Log);
    assert_eq!(item.preview(&g, 1, 2, 32).unwrap().as_bytes(), data);
    assert_eq!(item.preview(&g, 1, 2, 3), Err(Error::Capacity));
    assert_eq!(item.preview(&g, 3, 3, 32), Err(Error::Invalid));
}
#[test]
fn rejects_binaries_invalid_unicode_and_unknown_extensions() {
    let s = scope("chat");
    for (name, data, err) in [
        ("x.txt", &b"%PDF-1.7"[..], Error::Unsupported),
        ("x.txt", &b"PK\x03\x04"[..], Error::Unsupported),
        ("x.txt", &[0xff, 0xfe, 0x00, 0xd8][..], Error::Encoding),
        ("x.txt", &[0xff, 0xfe, 0x41][..], Error::Encoding),
        ("x.txt", &[0xc0, 0x80][..], Error::Encoding),
        ("x.txt", &b"a\0b"[..], Error::Encoding),
        ("x.pdf", &b"text"[..], Error::Unsupported),
    ] {
        let r = source(name, data);
        let g = grant(&s, &r);
        assert_eq!(
            ingest(&s, 9, &r, &g, data, limits(), || false).err(),
            Some(err)
        );
    }
}
#[test]
fn independent_caps_cancel_and_drift() {
    let s = scope("chat");
    let data = utf16("界界", true);
    let r = source("a.txt", &data);
    let g = grant(&s, &r);
    assert_eq!(
        ingest(
            &s,
            9,
            &r,
            &g,
            &data[..],
            Limits {
                input_bytes: 5,
                output_bytes: 100
            },
            || false
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        ingest(
            &s,
            9,
            &r,
            &g,
            &data[..],
            Limits {
                input_bytes: 100,
                output_bytes: 5
            },
            || false
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        ingest(&s, 9, &r, &g, &data[..], limits(), || true).err(),
        Some(Error::Cancelled)
    );
    assert_eq!(
        ingest(&s, 9, &r, &g, &b"changed"[..], limits(), || false).err(),
        Some(Error::Stale)
    );
}
#[test]
fn converted_bytes_indexed_with_derivative_grant_and_exact_ranges() {
    let s = scope("chat");
    let data = utf16("hello\nneedle α\n", true);
    let r = source("docs/a.txt", &data);
    let mut g = grant(&s, &r);
    let item = ingest(&s, 9, &r, &g, &data[..], limits(), || false).unwrap();
    let mut i = idx(&s);
    let d = item.index(&g, &mut i, 0).unwrap();
    let b = QueryBudget {
        bytes: 64,
        chunks: 2,
    };
    assert_eq!(
        i.search(&s, i.revision(), std::slice::from_ref(&r), "needle", b)
            .err(),
        Some(retrieval::Error::Stale)
    );
    let sel = i
        .search(&s, i.revision(), std::slice::from_ref(&d), "needle", b)
        .unwrap();
    assert_eq!(
        i.materialize(&s, &[d], &sel, b).unwrap()[0].text,
        "needle α\n"
    );
    g.admission = Admission::Sensitive;
    let rev = i.revision();
    assert_eq!(item.index(&g, &mut i, rev), Err(Error::Denied));
    assert_eq!(item.preview(&g, 1, 1, 32), Err(Error::Denied));
}
#[test]
fn rank_folder_prefix_is_segment_bound_and_only_allowed_sources_count() {
    let s = scope("chat");
    let mut i = idx(&s);
    let mut refs = Vec::new();
    for (p, t) in [
        ("src/a.txt", "apple other other other"),
        ("src/b.txt", "apple apple"),
        ("src2/x.txt", "apple apple apple"),
        ("src/secret.txt", "apple"),
    ] {
        let rev = i.revision();
        refs.push(
            i.upsert(
                &s,
                rev,
                Label::parse(p).unwrap(),
                Admission::ApprovedLocalText,
                t.as_bytes(),
            )
            .unwrap(),
        );
    }
    let folder = Label::parse("src").unwrap();
    let b = QueryBudget {
        bytes: 64,
        chunks: 1,
    };
    let sel = i
        .search_ranked(
            &s,
            i.revision(),
            &refs[..3],
            Some(&folder),
            "APPLE",
            b,
            || false,
        )
        .unwrap();
    assert_eq!(sel.references()[0].source(), &refs[1]);
    assert_eq!(sel.omitted(), 1);
    let empty = i
        .search_ranked(&s, i.revision(), &[], Some(&folder), "apple", b, || false)
        .unwrap();
    assert!(empty.references().is_empty());
}
#[test]
fn ranked_search_cancel_budget_stale_and_ties() {
    let s = scope("chat");
    let mut i = idx(&s);
    let z = i
        .upsert(
            &s,
            0,
            Label::parse("z").unwrap(),
            Admission::ApprovedLocalText,
            b"hit",
        )
        .unwrap();
    let a = i
        .upsert(
            &s,
            1,
            Label::parse("a").unwrap(),
            Admission::ApprovedLocalText,
            b"hit",
        )
        .unwrap();
    let b = QueryBudget {
        bytes: 3,
        chunks: 1,
    };
    let sel = i
        .search_ranked(&s, 2, &[z.clone(), a.clone()], None, "hit", b, || false)
        .unwrap();
    assert_eq!(sel.references()[0].source(), &a);
    assert_eq!(sel.omitted(), 1);
    assert_eq!(
        i.search_ranked(&s, 2, &[a.clone()], None, "hit", b, || true)
            .err(),
        Some(retrieval::Error::Cancelled)
    );
    i.remove(&s, 2, &a.label).unwrap();
    assert_eq!(
        i.materialize(&s, &[z], &sel, b).err(),
        Some(retrieval::Error::Stale)
    );
}
