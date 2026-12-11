#![cfg(feature = "skill-studio-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    library::Library,
    studio::{Package, Resource, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;

const SOURCE: &str = "---\nname: fixture\ndescription: Review code\n---\n# Review\n";
const EDIT: &str = "---\nname: fixture\ndescription: Review tests\n---\n# Tests\n";
fn scope(project: Option<&str>, chat: Option<&str>) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: project.map(|p| ProjectId::parse(p).unwrap()),
        conversation: chat.map(|c| ConversationId::parse(c).unwrap()),
    }
}
fn package<'a>(source: &'a str, resources: &'a [Resource<'a>]) -> Package<'a> {
    Package {
        directory_name: "fixture",
        origin: "local",
        source,
        resources,
    }
}
fn install(library: &mut Library, package: &Package<'_>) -> String {
    let digest = review_package(package).unwrap().review_sha256;
    library
        .import(library.revision(), package, &digest)
        .unwrap();
    digest
}
#[test]
fn create_import_export_and_delete_require_exact_revision_and_review() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let p = package(SOURCE, &[]);
    let hash = review_package(&p).unwrap().review_sha256;
    assert_eq!(
        lib.create(0, "fixture", "local", SOURCE, "bad"),
        Err(Error::Stale)
    );
    lib.create(0, "fixture", "local", SOURCE, &hash).unwrap();
    assert_eq!(lib.import(1, &p, &hash), Err(Error::Collision));
    assert_eq!(lib.export(0, "fixture", &hash), Err(Error::Stale));
    let exported = lib.export(1, "fixture", &hash).unwrap();
    assert_eq!(exported.source, SOURCE);
    assert_eq!(
        exported.with_package(|p| review_package(p).unwrap().review_sha256),
        hash
    );
    assert_eq!(lib.delete(1, "fixture", "bad"), Err(Error::Stale));
    lib.delete(1, "fixture", &hash).unwrap();
    assert_eq!(lib.reviews().count(), 0);
    assert_eq!(lib.revision(), 2);
}
#[test]
fn project_and_conversation_precedence_including_off_and_unassign() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let hash = install(&mut lib, &package(SOURCE, &[]));
    let project = scope(Some("p"), None);
    let chat = scope(Some("p"), Some("a"));
    let sibling = scope(Some("p"), Some("b"));
    let other = scope(Some("q"), Some("a"));
    assert!(lib.discover(&chat).unwrap().is_empty());
    lib.assign(1, &project, "fixture", &hash, SkillMode::Auto)
        .unwrap();
    lib.assign(2, &chat, "fixture", &hash, SkillMode::Off)
        .unwrap();
    assert!(lib.discover(&chat).unwrap().is_empty());
    assert_eq!(
        lib.effective_mode(&sibling, "fixture").unwrap(),
        SkillMode::Auto
    );
    assert_eq!(
        lib.effective_mode(&other, "fixture").unwrap(),
        SkillMode::Off
    );
    lib.unassign(3, &chat, "fixture", &hash).unwrap();
    assert_eq!(
        lib.effective_mode(&chat, "fixture").unwrap(),
        SkillMode::Auto
    );
}
#[test]
fn manual_activation_scope_and_revocation() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let hash = install(&mut lib, &package(SOURCE, &[]));
    let chat = scope(None, Some("a"));
    lib.assign(1, &chat, "fixture", &hash, SkillMode::Manual)
        .unwrap();
    let token = lib.discover(&chat).unwrap()[0].1.clone();
    assert_eq!(
        lib.materialize(&chat, &token, Activation::Manual),
        Ok("# Review\n")
    );
    assert_eq!(
        lib.materialize(&chat, &token, Activation::Suggested),
        Err(Error::Unavailable)
    );
    assert_eq!(
        lib.materialize(&scope(None, Some("b")), &token, Activation::Manual),
        Err(Error::Unavailable)
    );
    let mut foreign = chat.clone();
    foreign.owner = OwnerId::parse("other").unwrap();
    assert_eq!(
        lib.assign(2, &foreign, "fixture", &hash, SkillMode::Auto),
        Err(Error::Unavailable)
    );
    lib.assign(2, &chat, "fixture", &hash, SkillMode::Off)
        .unwrap();
    assert_eq!(
        lib.materialize(&chat, &token, Activation::Manual),
        Err(Error::Stale)
    );
}
#[test]
fn edit_revokes_all_assignments_and_invalidates_resource_references() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let resources = [Resource {
        path: "references/help.md",
        bytes: b"old",
    }];
    let hash = install(&mut lib, &package(SOURCE, &resources));
    let chat = scope(Some("p"), Some("a"));
    lib.assign(
        1,
        &scope(Some("p"), None),
        "fixture",
        &hash,
        SkillMode::Auto,
    )
    .unwrap();
    let token = lib.discover(&chat).unwrap()[0].1.clone();
    assert_eq!(
        lib.context_resource(&chat, &token, Activation::Suggested, "references/help.md"),
        Ok(b"old".as_slice())
    );
    let updated = package(EDIT, &resources);
    let new_hash = review_package(&updated).unwrap().review_sha256;
    assert_eq!(lib.edit(2, &hash, &updated, "wrong"), Err(Error::Stale));
    assert_eq!(lib.revision(), 2);
    lib.edit(2, &hash, &updated, &new_hash).unwrap();
    assert_eq!(
        lib.context_resource(&chat, &token, Activation::Suggested, "references/help.md"),
        Err(Error::Stale)
    );
    assert!(lib.discover(&chat).unwrap().is_empty());
    lib.assign(3, &chat, "fixture", &new_hash, SkillMode::Manual)
        .unwrap();
    let new_token = lib.discover(&chat).unwrap()[0].1.clone();
    assert_eq!(
        lib.materialize(&chat, &new_token, Activation::Manual),
        Ok("# Tests\n")
    );
}
#[test]
fn scripts_never_enter_context_and_export_preserves_original_bytes() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let resources = [
        Resource {
            path: "scripts/check.sh",
            bytes: b"exit 99",
        },
        Resource {
            path: "assets/logo.bin",
            bytes: &[0, 255],
        },
    ];
    let hash = install(&mut lib, &package(SOURCE, &resources));
    let chat = scope(None, Some("a"));
    lib.assign(1, &chat, "fixture", &hash, SkillMode::Auto)
        .unwrap();
    let token = lib.discover(&chat).unwrap()[0].1.clone();
    assert_eq!(
        lib.context_resource(&chat, &token, Activation::Suggested, "scripts/check.sh"),
        Err(Error::Unavailable)
    );
    assert_eq!(
        lib.context_resource(&chat, &token, Activation::Suggested, "assets/logo.bin"),
        Ok([0_u8, 255].as_slice())
    );
    let exported = lib.export(2, "fixture", &hash).unwrap();
    assert_eq!(exported.resources[0].bytes, b"exit 99");
}
#[test]
fn deletion_and_reimport_never_restore_previous_assignments() {
    let mut lib = Library::new(scope(None, None)).unwrap();
    let p = package(SOURCE, &[]);
    let hash = install(&mut lib, &p);
    let chat = scope(None, Some("a"));
    lib.assign(1, &scope(None, None), "fixture", &hash, SkillMode::Auto)
        .unwrap();
    let token = lib.discover(&chat).unwrap()[0].1.clone();
    lib.delete(2, "fixture", &hash).unwrap();
    lib.import(3, &p, &hash).unwrap();
    assert!(lib.discover(&chat).unwrap().is_empty());
    assert_eq!(
        lib.materialize(&chat, &token, Activation::Suggested),
        Err(Error::Stale)
    );
}
