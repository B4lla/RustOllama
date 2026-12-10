#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::*;
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};

const SOURCE: &str = include_str!("fixtures/f10/fixture/SKILL.md");
fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(chat).unwrap()),
    }
}
fn metadata() -> SkillMetadata {
    SkillMetadata {
        name: "fixture".into(),
        description: "Synthetic skill".into(),
        origin: "local_fixture".into(),
        source_sha256: Sha256::digest(SOURCE.as_bytes()).into(),
    }
}
fn catalog(chat: &str) -> SkillCatalog {
    let mut c = SkillCatalog::new(scope(chat)).unwrap();
    c.replace(vec![metadata()]).unwrap();
    c
}
#[test]
fn discovery_and_manual_activation_are_separate() {
    let mut c = catalog("chat");
    assert!(c.discover().is_empty());
    c.select("fixture", SkillMode::Manual).unwrap();
    let found = c.discover();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].metadata.description, "Synthetic skill");
    assert_eq!(
        c.activate(&found[0].reference, Activation::Suggested, SOURCE),
        Err(Error::Unavailable)
    );
    assert_eq!(
        c.activate(&found[0].reference, Activation::Manual, SOURCE),
        Ok(SOURCE)
    );
}
#[test]
fn auto_requires_current_reference_and_exact_bytes() {
    let mut c = catalog("chat");
    c.select("fixture", SkillMode::Auto).unwrap();
    let h = c.discover()[0].reference.clone();
    assert_eq!(c.activate(&h, Activation::Suggested, SOURCE), Ok(SOURCE));
    assert_eq!(
        c.activate(&h, Activation::Suggested, "changed"),
        Err(Error::Integrity)
    );
    c.select("fixture", SkillMode::Off).unwrap();
    assert!(c.discover().is_empty());
    assert_eq!(
        c.activate(&h, Activation::Manual, SOURCE),
        Err(Error::Unavailable)
    );
    c.select("fixture", SkillMode::Auto).unwrap();
    assert_eq!(
        c.activate(&h, Activation::Manual, SOURCE),
        Err(Error::Stale)
    );
}
#[test]
fn scope_and_collision() {
    let mut c = catalog("chat");
    c.select("fixture", SkillMode::Manual).unwrap();
    let h = c.discover()[0].reference.clone();
    let mut other = catalog("other");
    other.select("fixture", SkillMode::Manual).unwrap();
    assert_eq!(
        other.activate(&h, Activation::Manual, SOURCE),
        Err(Error::Unavailable)
    );
    let mut duplicate = metadata();
    duplicate.origin = "another".into();
    assert_eq!(
        c.replace(vec![metadata(), duplicate]),
        Err(Error::Collision)
    );
    assert!(c.discover().is_empty());
}
#[test]
fn source_and_metadata_caps() {
    let mut c = catalog("chat");
    c.select("fixture", SkillMode::Manual).unwrap();
    let h = c.discover()[0].reference.clone();
    assert_eq!(
        c.activate(&h, Activation::Manual, &"x".repeat(262_145)),
        Err(Error::Limit)
    );
    let mut m = metadata();
    m.name = "../fixture".into();
    assert_eq!(c.replace(vec![m]), Err(Error::Invalid));
    assert!(c.discover().is_empty());
}
#[test]
fn refresh_resets_selection() {
    let mut c = catalog("chat");
    c.select("fixture", SkillMode::Manual).unwrap();
    let h = c.discover()[0].reference.clone();
    c.replace(vec![metadata()]).unwrap();
    assert!(c.discover().is_empty());
    c.select("fixture", SkillMode::Manual).unwrap();
    assert_eq!(
        c.activate(&h, Activation::Manual, SOURCE),
        Err(Error::Stale)
    );
}
#[test]
fn exact_scope_and_catalog_limit() {
    let mut invalid_scope = scope("chat");
    invalid_scope.conversation = None;
    assert!(matches!(
        SkillCatalog::new(invalid_scope),
        Err(Error::Invalid)
    ));
    let mut c = catalog("chat");
    let items = (0..129)
        .map(|i| {
            let mut m = metadata();
            m.name = format!("fixture-{i}");
            m
        })
        .collect();
    assert_eq!(c.replace(items), Err(Error::Limit));
    assert!(c.discover().is_empty());
}
