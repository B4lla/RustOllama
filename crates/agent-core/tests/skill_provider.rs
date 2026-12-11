#![cfg(feature = "skill-studio-provider")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    library::{
        Library,
        context::SkillRequest,
        instruction_io::{Roots, discover},
        provider::{Budget, Prepared},
    },
    studio::{Package, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, Support, Version, WorkspaceId};
use ai_provider_gateway as gateway;
use ai_tool_broker::{Decision, Policy, Rule, Scope};
fn scope(chat: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: chat.then(|| ProjectId::parse("project").unwrap()),
        conversation: chat.then(|| ConversationId::parse("chat").unwrap()),
    }
}
fn provider() -> (
    gateway::Binding,
    gateway::AccountSnapshot,
    gateway::Negotiated,
) {
    let s = scope(true);
    let account = gateway::AccountKey {
        owner: s.owner.clone(),
        provider: gateway::ProviderId::parse("local").unwrap(),
        account: gateway::AccountId::parse("profile").unwrap(),
    };
    let pscope = gateway::Scope {
        owner: s.owner,
        workspace: s.workspace,
        project: s.project,
        conversation: s.conversation.unwrap(),
    };
    let profile = gateway::AccountSnapshot {
        key: account.clone(),
        scope: pscope.clone(),
        state: gateway::AccountState::Active,
        billing: gateway::Billing::Local,
        valid_until_ms: 1000,
    };
    let model = gateway::ModelId::parse("model").unwrap();
    let negotiated = gateway::Negotiated {
        account: account.clone(),
        model: model.clone(),
        revision: gateway::NegotiationId::parse("revision").unwrap(),
        contract: Version::V1,
        valid_until_ms: 1000,
        capabilities: gateway::Capabilities {
            chat: Support::Supported,
            context: Support::Supported,
            ..Default::default()
        },
        efforts: vec![],
    };
    let binding = gateway::Binding::admit(
        gateway::Selection {
            scope: pscope,
            account,
            model,
            mode: gateway::Mode::Inference,
            effort: None,
        },
        &profile,
        &negotiated,
        1,
    )
    .unwrap();
    (binding, profile, negotiated)
}
fn fixture() -> (Library, String) {
    let mut lib = Library::new(scope(false)).unwrap();
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: "---\nname: fixture\ndescription: Review\n---\nSkill body\n",
        resources: &[],
    };
    let hash = review_package(&p).unwrap().review_sha256;
    lib.import(0, &p, &hash).unwrap();
    lib.assign(1, &scope(true), "fixture", &hash, SkillMode::Manual)
        .unwrap();
    (lib, hash)
}
#[test]
fn bridge_delivers_exact_reviewed_bytes_and_checks_live_provider() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(root.join("AGENTS.md"), "Repository body").unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "src/main.rs", &roots).unwrap();
    let (lib, _) = fixture();
    let selection = lib.discover(&chat).unwrap()[0].1.clone();
    let requests = [SkillRequest {
        selection: &selection,
        activation: Activation::Manual,
        resources: &[],
    }];
    let (binding, profile, negotiated) = provider();
    let prepare = |attempt| {
        Prepared::prepare(
            binding.clone(),
            &lib,
            &chat,
            &discovery,
            &roots,
            &requests,
            "user",
            &RunId::parse("run").unwrap(),
            attempt,
            Budget {
                window: 1000,
                output_reserve: 100,
                margin: 20,
            },
            1024,
            [1; 32],
            |input| {
                assert_eq!(input.user_text, "user");
                assert_eq!(input.fragments[0].text, "Repository body");
                assert_eq!(input.fragments[1].text, "Skill body\n");
                Ok(b"exact request".to_vec())
            },
            |_| Ok(50),
        )
        .unwrap()
    };
    let plan = prepare(1);
    let policy = Policy::new(vec![Rule {
        scope: chat.clone(),
        action: plan.request().action,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    assert_eq!(
        plan.dispatch(
            &lib,
            &discovery,
            &roots,
            &requests,
            &profile,
            &negotiated,
            [1; 32],
            &policy,
            grant,
            2,
            |_, bytes, output| {
                assert_eq!(bytes, b"exact request");
                assert_eq!(output, 100);
                Ok(42)
            }
        ),
        Ok(42)
    );
    let plan = prepare(2);
    let grant = policy.approve(plan.request(), 1, 100).unwrap();
    let mut revoked = profile.clone();
    revoked.state = gateway::AccountState::Revoked;
    assert_eq!(
        plan.dispatch(
            &lib,
            &discovery,
            &roots,
            &requests,
            &revoked,
            &negotiated,
            [1; 32],
            &policy,
            grant,
            2,
            |_, _, _| Ok(0)
        ),
        Err(Error::Unavailable)
    );
}
#[test]
fn bridge_rejects_budget_overflow_and_changed_instructions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "src/main.rs", &roots).unwrap();
    let (lib, _) = fixture();
    let (binding, profile, negotiated) = provider();
    let budget = Budget {
        window: 100,
        output_reserve: 20,
        margin: 10,
    };
    let plan = |count| {
        Prepared::prepare(
            binding.clone(),
            &lib,
            &chat,
            &discovery,
            &roots,
            &[],
            "user",
            &RunId::parse("run").unwrap(),
            1,
            budget,
            1024,
            [1; 32],
            |_| Ok(b"wire".to_vec()),
            |_| Ok(count),
        )
    };
    assert!(matches!(plan(71), Err(Error::Limit)));
    let ready = plan(70).unwrap();
    let policy = Policy::new(vec![Rule {
        scope: chat,
        action: ready.request().action,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let grant = policy.approve(ready.request(), 1, 100).unwrap();
    std::fs::write(root.join("AGENTS.md"), "new").unwrap();
    assert_eq!(
        ready.dispatch(
            &lib,
            &discovery,
            &roots,
            &[],
            &profile,
            &negotiated,
            [1; 32],
            &policy,
            grant,
            2,
            |_, _, _| Ok(0)
        ),
        Err(Error::Stale)
    );
}
