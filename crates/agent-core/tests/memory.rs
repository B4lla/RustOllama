#![allow(clippy::unwrap_used)]
use ai_agent_core::{delegation::Error, memory::*};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
fn scope(session: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: session.then(|| ConversationId::parse("c").unwrap()),
    }
}
fn record(id: &str, evidence: &str) -> Record {
    Record {
        id: id.into(),
        content: "text".into(),
        evidence: EvidenceId::parse(evidence).unwrap(),
        expires_ms: 10,
    }
}
#[test]
fn semantic_opt_in_and_revocation() {
    let s = scope(false);
    let mut m = Memory::new(s.clone(), Kind::Semantic, 2, 8, 10).unwrap();
    assert_eq!(m.put(&s, true, record("a", "e1"), None), Err(Error::Denied));
    m.set_consent(&s, true).unwrap();
    assert_eq!(
        m.put(&s, false, record("a", "e1"), None),
        Err(Error::Denied)
    );
    m.put(&s, true, record("a", "e1"), None).unwrap();
    assert!(matches!(m.get(&s, false, "a"), Err(Error::Denied)));
    m.set_consent(&s, false).unwrap();
    m.set_consent(&s, true).unwrap();
    assert!(matches!(m.get(&s, true, "a"), Err(Error::Missing)));
}
#[test]
fn exact_scope_and_kind() {
    let s = scope(true);
    let mut m = Memory::new(s.clone(), Kind::Episodic, 2, 8, 10).unwrap();
    m.put(&s, false, record("a", "e1"), None).unwrap();
    let mut other = s.clone();
    other.conversation = Some(ConversationId::parse("other").unwrap());
    assert!(matches!(m.get(&other, false, "a"), Err(Error::Scope)));
    other = s.clone();
    other.owner = OwnerId::parse("other").unwrap();
    assert_eq!(m.delete(&other, "a"), Err(Error::Scope));
    assert!(Memory::new(s, Kind::Semantic, 2, 8, 10).is_err());
}
#[test]
fn bounded_create_edit_delete_and_ttl() {
    let s = scope(true);
    let mut m = Memory::new(s.clone(), Kind::Episodic, 2, 8, 10).unwrap();
    m.put(&s, false, record("a", "e1"), None).unwrap();
    m.put(&s, false, record("b", "e2"), None).unwrap();
    assert_eq!(m.put(&s, false, record("c", "e3"), None), Err(Error::Limit));
    assert_eq!(
        m.put(&s, false, record("a", "e3"), None),
        Err(Error::Duplicate)
    );
    assert_eq!(
        m.put(
            &s,
            false,
            record("a", "e3"),
            Some(&EvidenceId::parse("wrong").unwrap())
        ),
        Err(Error::Stale)
    );
    m.put(
        &s,
        false,
        record("a", "e3"),
        Some(&EvidenceId::parse("e1").unwrap()),
    )
    .unwrap();
    m.delete(&s, "b").unwrap();
    assert_eq!(
        m.get(&s, false, "a").unwrap().evidence,
        EvidenceId::parse("e3").unwrap()
    );
    m.advance(10).unwrap();
    assert!(matches!(m.get(&s, false, "a"), Err(Error::Missing)));
    assert_eq!(m.advance(9), Err(Error::Clock));
    assert_eq!(
        m.put(&s, false, record("a", "e4"), None),
        Err(Error::Invalid)
    );
}
#[test]
fn aggregate_bytes_not_just_record_count() {
    let s = scope(true);
    let mut m = Memory::new(s.clone(), Kind::Episodic, 10, 5, 10).unwrap();
    m.put(&s, false, record("a", "e1"), None).unwrap();
    assert_eq!(m.put(&s, false, record("b", "e2"), None), Err(Error::Limit));
    assert!(matches!(m.get(&s, false, "b"), Err(Error::Missing)));
}
