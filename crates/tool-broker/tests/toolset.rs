#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::toolset::*;
use ai_tool_broker::{Action, Scope};
use sha2::{Digest, Sha256};

const SCHEMA: &str = include_str!("fixtures/f10-schema.json");
fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(chat).unwrap()),
    }
}
fn descriptor(account: &str, name: &str) -> ToolDescriptor {
    ToolDescriptor {
        key: ToolKey {
            connector: "fixture".into(),
            account: account.into(),
            name: name.into(),
            version: "v1".into(),
        },
        description: "Read synthetic metadata".into(),
        schema_sha256: Sha256::digest(SCHEMA.as_bytes()).into(),
        action: Action::Read,
    }
}
fn registry(chat: &str, items: Vec<ToolDescriptor>) -> ToolRegistry {
    let mut r = ToolRegistry::new(scope(chat)).unwrap();
    r.replace(items, 10, 100).unwrap();
    r
}

#[test]
fn default_off_and_lazy_schema() {
    let d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    assert!(r.search("read", 10, 11).unwrap().is_empty());
    assert!(r.prompt_entries(11).unwrap().is_empty());
    r.select(&d.key, ToolExposureMode::OnDemand, 12).unwrap();
    assert!(r.prompt_entries(12).unwrap().is_empty());
    let candidates = r.search("READ", 10, 12).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(r.describe(&candidates[0].handle, SCHEMA, 13), Ok(SCHEMA));
    assert_eq!(
        r.describe(&candidates[0].handle, "{}", 13),
        Err(Error::Integrity)
    );
}
#[test]
fn disable_removes_prompt_and_blocks_old_handle() {
    let d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    r.select(&d.key, ToolExposureMode::AlwaysExposed, 11)
        .unwrap();
    let handle = r.prompt_entries(11).unwrap()[0].handle.clone();
    assert_eq!(r.check_call(&handle, 12), Ok(Action::Read));
    r.select(&d.key, ToolExposureMode::Off, 13).unwrap();
    assert!(r.prompt_entries(13).unwrap().is_empty());
    assert!(r.search("read", 10, 13).unwrap().is_empty());
    assert_eq!(r.check_call(&handle, 13), Err(Error::Unavailable));
    r.select(&d.key, ToolExposureMode::OnDemand, 14).unwrap();
    assert_eq!(r.check_call(&handle, 14), Err(Error::Stale));
}
#[test]
fn account_and_chat_are_not_interchangeable() {
    let a = descriptor("a", "read");
    let b = descriptor("b", "read");
    let mut r = registry("chat", vec![a.clone(), b.clone()]);
    r.select(&a.key, ToolExposureMode::OnDemand, 11).unwrap();
    let found = r.search("read", 10, 12).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].descriptor.key, a.key);
    let mut other = registry("other", vec![a.clone(), b]);
    other
        .select(&a.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    assert_eq!(
        other.check_call(&found[0].handle, 12),
        Err(Error::Unavailable)
    );
}
#[test]
fn refresh_requires_explicit_reselection_and_rejects_duplicate() {
    let d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    r.select(&d.key, ToolExposureMode::OnDemand, 11).unwrap();
    let handle = r.search("read", 1, 11).unwrap()[0].handle.clone();
    let mut changed = d.clone();
    changed.schema_sha256 = [2; 32];
    r.replace(vec![changed.clone()], 12, 100).unwrap();
    assert!(r.search("read", 1, 12).unwrap().is_empty());
    r.select(&changed.key, ToolExposureMode::OnDemand, 13)
        .unwrap();
    assert_eq!(r.check_call(&handle, 13), Err(Error::Stale));
    assert_eq!(
        r.replace(vec![d.clone(), d], 14, 100),
        Err(Error::Duplicate)
    );
    assert!(matches!(r.search("read", 1, 14), Err(Error::Unavailable)));
}
#[test]
fn ttl_clock_and_disconnect_fail_closed() {
    let d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    r.select(&d.key, ToolExposureMode::OnDemand, 11).unwrap();
    let h = r.search("read", 1, 12).unwrap()[0].handle.clone();
    assert_eq!(r.check_call(&h, 11), Err(Error::Clock));
    assert_eq!(r.check_call(&h, 100), Err(Error::Unavailable));
    assert_eq!(r.check_call(&h, 99), Err(Error::Clock));
    r.replace(vec![d.clone()], 101, 200).unwrap();
    r.select(&d.key, ToolExposureMode::OnDemand, 101).unwrap();
    let h = r.search("read", 1, 101).unwrap()[0].handle.clone();
    r.disconnect().unwrap();
    assert_eq!(r.check_call(&h, 102), Err(Error::Unavailable));
}
#[test]
fn limits_and_invalid_namespace() {
    let mut d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    r.select(&d.key, ToolExposureMode::OnDemand, 11).unwrap();
    assert!(matches!(r.search("", 1, 11), Err(Error::Invalid)));
    assert!(matches!(r.search("read", 33, 11), Err(Error::Invalid)));
    let h = r.search("read", 1, 11).unwrap()[0].handle.clone();
    assert_eq!(r.describe(&h, &"x".repeat(65_537), 11), Err(Error::Limit));
    d.key.name = "../shell".into();
    assert_eq!(r.replace(vec![d], 12, 100), Err(Error::Invalid));
}
#[test]
fn exposure_is_not_broker_authority() {
    use ai_tool_broker::{Decision, Policy, Request};
    let d = descriptor("a", "read");
    let mut r = registry("chat", vec![d.clone()]);
    r.select(&d.key, ToolExposureMode::AlwaysExposed, 11)
        .unwrap();
    let h = r.prompt_entries(11).unwrap()[0].handle.clone();
    let action = r.check_call(&h, 12).unwrap();
    let request = Request {
        scope: scope("chat"),
        action,
        fingerprint: [1; 32],
    };
    assert_eq!(Policy::default().decide(&request), Decision::Deny);
}
#[test]
fn exact_scope_and_catalog_limit() {
    let mut invalid_scope = scope("chat");
    invalid_scope.conversation = None;
    assert!(matches!(
        ToolRegistry::new(invalid_scope),
        Err(Error::Invalid)
    ));
    let mut r = registry("chat", vec![]);
    let items = (0..257)
        .map(|i| descriptor("a", &format!("read-{i}")))
        .collect();
    assert_eq!(r.replace(items, 11, 100), Err(Error::Limit));
    assert!(matches!(r.prompt_entries(11), Err(Error::Unavailable)));
}
