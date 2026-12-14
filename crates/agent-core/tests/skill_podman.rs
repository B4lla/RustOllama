#![cfg(all(feature = "skill-studio-storage", target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::library::podman::attempt_name;
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::Scope;
#[test]
fn attempt_names_are_bound_to_identity_run_attempt_and_executor() {
    let scope = Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: Some(ConversationId::parse("chat").unwrap()),
    };
    let run = RunId::parse("run").unwrap();
    let name = attempt_name(&scope, &run, 1, &[1; 32]);
    assert!(name.starts_with("rust-ai-skill-"));
    assert_eq!(name, attempt_name(&scope, &run, 1, &[1; 32]));
    assert_ne!(name, attempt_name(&scope, &run, 2, &[1; 32]));
    assert_ne!(name, attempt_name(&scope, &run, 1, &[2; 32]));
    let mut other = scope;
    other.conversation = Some(ConversationId::parse("other").unwrap());
    assert_ne!(name, attempt_name(&other, &run, 1, &[1; 32]));
}
