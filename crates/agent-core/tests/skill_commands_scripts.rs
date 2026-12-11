#![cfg(feature = "skill-studio-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    instructions::Level,
    library::{
        Library,
        commands::{Commands, Definition},
        instruction_io::{Roots, discover},
        scripts::{Limits, Plan},
    },
    studio::{Package, Resource, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
use std::fs;

const SOURCE: &str = "---\nname: fixture\ndescription: Review tests\n---\n# Review\n";
fn scope(project: bool, chat: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: project.then(|| ProjectId::parse("project").unwrap()),
        conversation: chat.then(|| ConversationId::parse("chat").unwrap()),
    }
}
fn fixture() -> (Library, String) {
    let mut lib = Library::new(scope(false, false)).unwrap();
    let resources = [Resource {
        path: "scripts/check.sh",
        bytes: b"exit 0",
    }];
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: SOURCE,
        resources: &resources,
    };
    let hash = review_package(&p).unwrap().review_sha256;
    lib.import(0, &p, &hash).unwrap();
    lib.assign(1, &scope(true, false), "fixture", &hash, SkillMode::Manual)
        .unwrap();
    (lib, hash)
}
fn definition(hash: &str) -> Definition {
    Definition {
        name: "review".into(),
        aliases: vec!["rv".into()],
        description: "Review selected code".into(),
        skill: "fixture".into(),
        review_sha256: hash.into(),
    }
}
#[test]
fn commands_create_edit_alias_invoke_remove() {
    let (lib, hash) = fixture();
    let chat = scope(true, true);
    let mut commands = Commands::new(scope(false, false)).unwrap();
    commands.put(&lib, 0, definition(&hash)).unwrap();
    assert_eq!(commands.available(&lib, &chat).unwrap().len(), 1);
    let result = commands
        .invoke(&lib, &chat, "/rv src/main.rs; literal")
        .unwrap();
    assert_eq!(result.command, "review");
    assert_eq!(result.user_text, "src/main.rs; literal");
    assert_eq!(
        lib.materialize(&chat, &result.selection, Activation::Manual),
        Ok("# Review\n")
    );
    let mut changed = definition(&hash);
    changed.aliases = vec!["inspect".into()];
    commands.put(&lib, 1, changed).unwrap();
    assert!(commands.invoke(&lib, &chat, "/rv").is_err());
    assert!(commands.invoke(&lib, &chat, "/inspect").is_ok());
    commands.remove(2, "review").unwrap();
    assert!(commands.available(&lib, &chat).unwrap().is_empty());
}
#[test]
fn commands_reject_collisions_reserved_names_and_disabled_skills() {
    let (mut lib, hash) = fixture();
    let mut commands = Commands::new(scope(false, false)).unwrap();
    commands.put(&lib, 0, definition(&hash)).unwrap();
    let mut other = definition(&hash);
    other.name = "other".into();
    assert_eq!(commands.put(&lib, 1, other.clone()), Err(Error::Collision));
    other.aliases = vec!["help".into()];
    assert_eq!(commands.put(&lib, 1, other), Err(Error::Invalid));
    assert_eq!(commands.revision(), 1);
    let chat = scope(true, true);
    lib.assign(2, &chat, "fixture", &hash, SkillMode::Off)
        .unwrap();
    assert!(commands.available(&lib, &chat).unwrap().is_empty());
    assert!(commands.invoke(&lib, &chat, "/review").is_err());
}
fn script(lib: &Library, attempt: u64) -> Plan {
    let chat = scope(true, true);
    let selected = lib.discover(&chat).unwrap()[0].1.clone();
    Plan::prepare(
        lib,
        &chat,
        &selected,
        "scripts/check.sh",
        "trusted-profile",
        [9; 32],
        vec!["literal".into()],
        RunId::parse("run").unwrap(),
        attempt,
        Limits {
            timeout_ms: 1000,
            output_bytes: 4096,
        },
    )
    .unwrap()
}
fn policy(plan: &Plan, decision: Decision) -> Policy {
    Policy::new(vec![Rule {
        scope: plan.request().scope.clone(),
        action: Action::Execute,
        decision,
        fingerprint: Some(plan.request().fingerprint),
    }])
}
#[test]
fn script_dispatch_requires_exact_live_approval_and_binding() {
    let (lib, _) = fixture();
    let plan = script(&lib, 1);
    let ask = policy(&plan, Decision::Ask);
    let grant = ask.approve(plan.request(), 1, 100).unwrap();
    let result = plan.dispatch(&lib, [9; 32], &ask, grant, 2, |input| {
        assert_eq!(input.script, b"exit 0");
        assert_eq!(input.args, &["literal".to_owned()]);
        assert_eq!(input.attempt, 1);
        Ok(42)
    });
    assert_eq!(result, Ok(42));
    let plan = script(&lib, 2);
    let ask = policy(&plan, Decision::Ask);
    let grant = ask.approve(plan.request(), 1, 100).unwrap();
    assert_eq!(
        plan.dispatch(&lib, [8; 32], &ask, grant, 2, |_| Ok(0)),
        Err(Error::Stale)
    );
}
#[test]
fn script_rejects_replayed_approval_revocation_and_expiry() {
    let (mut lib, hash) = fixture();
    let first = script(&lib, 1);
    let second = script(&lib, 2);
    let ask = Policy::new(vec![Rule {
        scope: first.request().scope.clone(),
        action: Action::Execute,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let grant = ask.approve(first.request(), 1, 100).unwrap();
    assert_eq!(
        second.dispatch(&lib, [9; 32], &ask, grant, 2, |_| Ok(0)),
        Err(Error::Unavailable)
    );
    let plan = script(&lib, 3);
    let grant = ask.approve(plan.request(), 1, 100).unwrap();
    assert_eq!(
        plan.dispatch(&lib, [9; 32], &ask, grant, 100, |_| Ok(0)),
        Err(Error::Unavailable)
    );
    let plan = script(&lib, 4);
    let grant = ask.approve(plan.request(), 1, 100).unwrap();
    lib.assign(2, &scope(true, true), "fixture", &hash, SkillMode::Off)
        .unwrap();
    assert_eq!(
        plan.dispatch(&lib, [9; 32], &ask, grant, 2, |_| Ok(0)),
        Err(Error::Stale)
    );
}
#[test]
fn agents_reads_only_ancestors_and_detects_added_or_modified_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src/api")).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    fs::write(root.join("AGENTS.md"), "root").unwrap();
    fs::write(root.join("src/AGENTS.md"), "src").unwrap();
    fs::write(root.join("other/AGENTS.md"), "ignore").unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true, true);
    let found = discover(&chat, "src/api/main.rs", &roots).unwrap();
    assert_eq!(
        found
            .plan
            .ordered
            .iter()
            .map(|r| r.level)
            .collect::<Vec<_>>(),
        vec![Level::Project, Level::Directory]
    );
    assert_eq!(
        found
            .candidates()
            .iter()
            .map(|c| c.text)
            .collect::<Vec<_>>(),
        vec!["root", "src"]
    );
    assert!(found.revalidate(&chat, &roots).is_ok());
    fs::write(root.join("src/api/AGENTS.md"), "new").unwrap();
    assert_eq!(found.revalidate(&chat, &roots), Err(Error::Stale));
    assert!(discover(&chat, "../other/main.rs", &roots).is_err());
}
#[cfg(unix)]
#[test]
fn agents_rejects_symlinked_instruction_or_ancestor() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::write(root.join("outside"), "outside").unwrap();
    symlink(root.join("outside"), root.join("AGENTS.md")).unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    assert!(discover(&scope(true, true), "src/main.rs", &roots).is_err());
}
