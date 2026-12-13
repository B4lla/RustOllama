#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{
    Scope, connectors::ConnectorManager, marketplace_catalog as m, registry_sync as r,
};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn row(name: &str, version: &str, status: &str, url: &str) -> serde_json::Value {
    serde_json::json!({"server":{"name":name,"version":version,"description":"Fixture server","remotes":[{"type":"streamable-http","url":url}]},
        "_meta":{"io.modelcontextprotocol.registry/official":{"status":status,"isLatest":true}}})
}
fn page(rows: Vec<serde_json::Value>, cursor: Option<&str>) -> Vec<u8> {
    let count = rows.len();
    serde_json::to_vec(
        &serde_json::json!({"servers":rows,"metadata":{"count":count,"nextCursor":cursor}}),
    )
    .unwrap()
}
fn session(s: &Scope) -> r::Session {
    r::Session::start(s.clone(), [1; 32], "weather", r::Versions::All, 2, 1, 1000).unwrap()
}
#[test]
fn cursor_is_opaque_and_search_is_not_a_global_mirror() {
    let s = scope();
    let mut x = session(&s);
    let p = x.next_request(&s, 2).unwrap();
    assert!(p.url().ends_with("search=weather"));
    assert!(
        !x.accept(
            &s,
            p,
            &page(
                vec![row(
                    "com.example/weather",
                    "1",
                    "active",
                    "https://example.com/mcp"
                )],
                Some("x&limit=100")
            ),
            3,
            true
        )
        .unwrap()
    );
    let p = x.next_request(&s, 4).unwrap();
    assert!(p.url().ends_with("cursor=x%26limit%3D100"));
    assert!(
        x.accept(
            &s,
            p,
            &page(
                vec![row(
                    "com.example/weather",
                    "2",
                    "deprecated",
                    "https://example.com/mcp"
                )],
                None
            ),
            5,
            true
        )
        .unwrap()
    );
    let snapshot = x.finish(&s, 6, 100).unwrap();
    assert_eq!(snapshot.records(&s).unwrap().count(), 2);
}
#[test]
fn rejects_duplicate_versions_and_incomplete_publication() {
    let s = scope();
    let mut x = session(&s);
    let a = row(
        "com.example/weather",
        "1",
        "active",
        "https://example.com/mcp",
    );
    let p = x.next_request(&s, 2).unwrap();
    x.accept(&s, p, &page(vec![a.clone()], Some("a")), 3, true)
        .unwrap();
    let p = x.next_request(&s, 4).unwrap();
    assert_eq!(
        x.accept(&s, p, &page(vec![a], None), 5, true),
        Err(r::Error::Duplicate)
    );
    assert_eq!(x.finish(&s, 6, 100).err(), Some(r::Error::Incomplete));
}
#[test]
fn templates_headers_and_nonactive_rows_cannot_be_promoted() {
    let s = scope();
    let mut x = session(&s);
    let p = x.next_request(&s, 2).unwrap();
    let a = row(
        "com.example/weather",
        "1",
        "active",
        "https://{tenant}.example.com/mcp",
    );
    let b = row(
        "com.example/weather",
        "2",
        "deleted",
        "https://example.com/mcp",
    );
    x.accept(&s, p, &page(vec![a, b], None), 3, true).unwrap();
    let snapshot = x.finish(&s, 4, 100).unwrap();
    for d in snapshot.records(&s).unwrap() {
        assert_eq!(
            snapshot
                .review_remote(
                    &s,
                    &d.key,
                    r::RemoteReview {
                        discovery: d.digest,
                        endpoint: "https://example.com/mcp",
                        publisher: "Fixture",
                        license: "Apache-2.0",
                        manifest: [2; 32],
                        evidence: [3; 32],
                        confirmed: true
                    },
                    5
                )
                .err(),
            Some(r::Error::Denied)
        );
    }
}
#[test]
fn explicit_promotion_then_deprecation_withdraws_catalog_version() {
    let s = scope();
    let mut x = session(&s);
    let p = x.next_request(&s, 2).unwrap();
    x.accept(
        &s,
        p,
        &page(
            vec![row(
                "com.example/weather",
                "1",
                "active",
                "https://example.com/mcp",
            )],
            None,
        ),
        3,
        true,
    )
    .unwrap();
    let snapshot = x.finish(&s, 4, 100).unwrap();
    let d = snapshot.records(&s).unwrap().next().unwrap();
    let review = snapshot
        .review_remote(
            &s,
            &d.key,
            r::RemoteReview {
                discovery: d.digest,
                endpoint: "https://example.com/mcp",
                publisher: "Fixture",
                license: "Apache-2.0",
                manifest: [2; 32],
                evidence: [3; 32],
                confirmed: true,
            },
            5,
        )
        .unwrap();
    let mut c = m::Catalog::new(s.clone(), [4; 32]).unwrap();
    let mut manager = ConnectorManager::new(s.clone(), [5; 32]).unwrap();
    let rev = c
        .reconcile_registry(&s, 0, &snapshot, vec![review], &mut manager, 5)
        .unwrap();
    let p = c.page(&s, rev, &Default::default(), None, 10, 6).unwrap();
    assert_eq!(p.cards.len(), 1);
    assert_eq!(p.cards[0].trust, m::Trust::PublisherReviewed);
    assert_eq!(p.cards[0].entry.risk, m::Risk::Unknown);
    let mut y =
        r::Session::start(s.clone(), [6; 32], "weather", r::Versions::All, 2, 7, 1000).unwrap();
    let p = y.next_request(&s, 8).unwrap();
    y.accept(
        &s,
        p,
        &page(
            vec![row(
                "com.example/weather",
                "1",
                "deprecated",
                "https://example.com/mcp",
            )],
            None,
        ),
        9,
        true,
    )
    .unwrap();
    let snapshot = y.finish(&s, 10, 100).unwrap();
    let rev = c
        .reconcile_registry(&s, rev, &snapshot, vec![], &mut manager, 11)
        .unwrap();
    assert_eq!(
        c.page(&s, rev, &Default::default(), None, 10, 12)
            .unwrap()
            .total,
        0
    );
}
#[test]
fn missing_transport_authority_and_bad_count_fail_closed() {
    let s = scope();
    let mut x = session(&s);
    let p = x.next_request(&s, 2).unwrap();
    assert_eq!(
        x.accept(&s, p, &page(vec![], None), 3, false),
        Err(r::Error::Denied)
    );
    let p = x.next_request(&s, 4).unwrap();
    assert_eq!(
        x.accept(&s, p, br#"{"servers":[],"metadata":{"count":1}}"#, 5, true),
        Err(r::Error::Invalid)
    );
    assert_eq!(x.finish(&s, 6, 100).err(), Some(r::Error::Incomplete));
}
