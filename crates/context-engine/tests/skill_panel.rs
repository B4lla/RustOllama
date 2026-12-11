#![cfg(feature = "skill-panel")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, SkillMode, instructions,
    library::{
        Library,
        context::{self, SkillRequest},
    },
    studio::{Package, Resource, review_package},
};
use ai_context_engine::{
    self as c,
    selection::{
        self as s,
        dashboard::{OriginRecord, PanelAccess, Provenance},
        skill_panel::{ReviewedTurn, SkillPanelAuthorization, SourceIdentity},
    },
};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, ProjectId, WorkspaceId};
use sha2::{Digest, Sha256};
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn scope() -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn broker_scope() -> ai_tool_broker::Scope {
    let s = scope();
    ai_tool_broker::Scope {
        owner: s.owner,
        workspace: s.workspace,
        project: s.project,
        conversation: Some(s.conversation),
    }
}
fn digest(text: &str) -> c::Hash {
    Sha256::digest(text.as_bytes()).into()
}
fn library() -> (Library, String) {
    let mut workspace = broker_scope();
    workspace.project = None;
    workspace.conversation = None;
    let mut lib = Library::new(workspace).unwrap();
    let package = Package {
        directory_name: "fixture",
        origin: "local",
        source: "---\nname: fixture\ndescription: Review tests\nmetadata:\n  version: '1.2'\n---\nReview only.\n",
        resources: &[Resource {
            path: "references/help.md",
            bytes: b"Help text",
        }],
    };
    let review = review_package(&package).unwrap();
    lib.import(0, &package, &review.review_sha256).unwrap();
    lib.assign(
        1,
        &broker_scope(),
        "fixture",
        &review.review_sha256,
        SkillMode::Auto,
    )
    .unwrap();
    (lib, review.review_sha256)
}
fn session(bundle: &context::TurnContext, ids: &[String]) -> s::Session {
    let items = bundle
        .fragments()
        .iter()
        .zip(ids)
        .map(|(f, id)| c::Item {
            id: id.clone(),
            category: match &f.origin {
                context::Origin::Instruction(_) => c::Category::ProjectInstructions,
                _ => c::Category::Skill,
            },
            content: f.sha256,
            origin: ev("reviewed-origin"),
            bytes: f.text.len() as u64,
            pinned: false,
            critical: false,
            confidentiality: c::Confidentiality::LocalOnly,
            sources: vec![],
            tokens: Observation::Unknown,
        })
        .collect::<Vec<_>>();
    let hints = items
        .iter()
        .map(|i| s::Hint {
            id: i.id.clone(),
            content: i.content,
            revision: None,
            priority: s::Priority::Normal,
            last_used_turn: 1,
            dependencies: vec![],
            terms: vec![],
            may_exclude: false,
            evidence: ev("classify"),
        })
        .collect();
    s::Session::new(
        c::Ledger::new(
            scope(),
            c::Binding {
                model: [1; 32],
                tokenizer: [2; 32],
                template_and_tools: [3; 32],
            },
            c::Budget {
                window: 1000,
                output_reserve: 100,
                margin: 20,
            },
            items,
        )
        .unwrap(),
        [4; 32],
        [5; 32],
        1,
        hints,
    )
    .unwrap()
}
struct Access {
    deny: bool,
    checks: usize,
}
impl PanelAccess for Access {
    fn authorize_snapshot(
        &mut self,
        _: &c::Scope,
        _: c::Hash,
        _: u64,
    ) -> Result<EvidenceId, c::Error> {
        Ok(ev("metadata"))
    }
    fn origin(&mut self, _: &c::Scope, _: &c::Item) -> Result<Option<OriginRecord>, c::Error> {
        Ok(None)
    }
}
impl SkillPanelAuthorization for Access {
    fn authorize_source(
        &mut self,
        _: &c::Scope,
        _: &c::Item,
        source: SourceIdentity<'_>,
    ) -> Result<(), c::Error> {
        self.checks += 1;
        if self.deny {
            return Err(c::Error::Protected);
        }
        assert_ne!(source.instruction_plan, [0; 32]);
        assert_eq!(source.library_revision, 2);
        if matches!(
            source.origin,
            context::Origin::Skill(_) | context::Origin::Resource { .. }
        ) {
            assert!(source.package_review.is_some());
        }
        Ok(())
    }
}
#[test]
fn actual_skill_and_agents_provenance_paginate_and_revoke() {
    let (mut library, hash) = library();
    let text = "repository conventions";
    let candidates = [instructions::Candidate {
        reference: instructions::InstructionRef {
            level: instructions::Level::Project,
            origin: "project-agents".into(),
            directory: String::new(),
            sha256: digest(text),
        },
        text,
    }];
    let plan = instructions::resolve(&broker_scope(), "src/lib.rs", &candidates).unwrap();
    let selected = library.discover(&broker_scope()).unwrap()[0].1.clone();
    let requests = [SkillRequest {
        selection: &selected,
        activation: Activation::Suggested,
        resources: &["references/help.md"],
    }];
    let bundle = context::assemble(
        &library,
        &broker_scope(),
        &plan,
        &candidates,
        &requests,
        1024,
    )
    .unwrap();
    let ids = vec!["agents".into(), "skill".into(), "resource".into()];
    let session = session(&bundle, &ids);
    let mut access = Access {
        deny: false,
        checks: 0,
    };
    {
        let turn = ReviewedTurn {
            library: &library,
            context: &bundle,
            candidates: &candidates,
            requests: &requests,
            item_ids: &ids,
        };
        let capture = session
            .capture_with_skills(&scope(), &mut access, &turn, None, 2)
            .unwrap();
        assert_eq!(capture.instructions.page.total, 3);
        assert!(
            matches!(&capture.instructions.page.entries[0].provenance,Provenance::Instruction{label} if label.contains("project-agents"))
        );
        assert!(
            matches!(&capture.instructions.page.entries[1].provenance,Provenance::Skill{name,version:Some(v)} if name=="fixture"&&v=="1.2")
        );
        let cursor = capture.instructions.next.unwrap();
        let page = session
            .skill_panel_page(&scope(), &mut access, &turn, 2, Some(cursor))
            .unwrap();
        assert!(
            matches!(&page.page.entries[0].provenance,Provenance::SkillResource{relative_label,..} if relative_label=="references/help.md")
        );
        assert!(
            !serde_json::to_string(&capture.instructions.page)
                .unwrap()
                .contains("Review only.")
        );
        access.deny = true;
        assert!(matches!(
            session.skill_panel_page(&scope(), &mut access, &turn, 2, Some(cursor)),
            Err(c::Error::Protected)
        ));
        access.deny = false;
        let wrong = vec!["skill".into(), "agents".into(), "resource".into()];
        let wrong_turn = ReviewedTurn {
            item_ids: &wrong,
            ..turn
        };
        assert!(matches!(
            session.capture_with_skills(&scope(), &mut access, &wrong_turn, None, 2),
            Err(c::Error::Stale)
        ));
    }
    library
        .assign(2, &broker_scope(), "fixture", &hash, SkillMode::Off)
        .unwrap();
    let stale = ReviewedTurn {
        library: &library,
        context: &bundle,
        candidates: &candidates,
        requests: &requests,
        item_ids: &ids,
    };
    assert!(matches!(
        session.capture_with_skills(&scope(), &mut access, &stale, None, 2),
        Err(c::Error::Stale | c::Error::Protected)
    ));
}
