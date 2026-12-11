#![cfg(feature = "skill-studio-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode, instructions,
    library::{Library, context, package_io, snapshot},
    studio::{Package, Resource, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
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
    let mut library = Library::new(scope(false, false)).unwrap();
    let resources = [
        Resource {
            path: "references/help.md",
            bytes: b"help",
        },
        Resource {
            path: "assets/logo.bin",
            bytes: &[255],
        },
        Resource {
            path: "scripts/check.sh",
            bytes: b"exit 1",
        },
    ];
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: SOURCE,
        resources: &resources,
    };
    let hash = review_package(&p).unwrap().review_sha256;
    library.import(0, &p, &hash).unwrap();
    library
        .assign(1, &scope(true, false), "fixture", &hash, SkillMode::Auto)
        .unwrap();
    (library, hash)
}
#[test]
fn snapshot_roundtrip_preserves_bytes_modes_and_revision() {
    let (mut library, hash) = fixture();
    library
        .assign(2, &scope(true, true), "fixture", &hash, SkillMode::Off)
        .unwrap();
    let saved = library.snapshot().unwrap();
    let mut encoded = Vec::new();
    saved.write_to(&mut encoded).unwrap();
    let recovered = Library::restore_from(
        scope(false, false),
        saved.receipt(),
        encoded.as_slice(),
        |_| true,
    )
    .unwrap();
    assert_eq!(recovered.revision(), 3);
    assert_eq!(recovered.snapshot().unwrap().bytes(), saved.bytes());
    assert_eq!(
        recovered.effective_mode(&scope(true, false), "fixture"),
        Ok(SkillMode::Auto)
    );
    assert_eq!(
        recovered.effective_mode(&scope(true, true), "fixture"),
        Ok(SkillMode::Off)
    );
    assert_eq!(
        recovered
            .export(3, "fixture", &hash)
            .unwrap()
            .resources
            .len(),
        3
    );
}
#[test]
fn snapshot_rejects_bad_receipt_scope_membership_and_trailing_data() {
    let (library, _) = fixture();
    let saved = library.snapshot().unwrap();
    let mut bad = saved.bytes().to_vec();
    bad.push(0);
    assert!(matches!(
        Library::restore(scope(false, false), saved.receipt(), &bad, |_| true),
        Err(Error::Integrity)
    ));
    let forged = snapshot::Receipt {
        revision: saved.receipt().revision,
        sha256: Sha256::digest(&bad).into(),
    };
    assert!(matches!(
        Library::restore(scope(false, false), forged, &bad, |_| true),
        Err(Error::Invalid)
    ));
    let mut foreign = scope(false, false);
    foreign.workspace = WorkspaceId::parse("foreign").unwrap();
    assert!(matches!(
        Library::restore(foreign, saved.receipt(), saved.bytes(), |_| true),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        Library::restore(scope(false, false), saved.receipt(), saved.bytes(), |_| {
            false
        }),
        Err(Error::Unavailable)
    ));
    let wrong = snapshot::Receipt {
        revision: 1,
        ..saved.receipt()
    };
    assert!(matches!(
        Library::restore(scope(false, false), wrong, saved.bytes(), |_| true),
        Err(Error::Stale)
    ));
}
#[test]
fn context_orders_instructions_skills_and_explicit_resources() {
    let (library, _) = fixture();
    let chat = scope(true, true);
    let text = "repository conventions";
    let c = instructions::Candidate {
        reference: instructions::InstructionRef {
            level: instructions::Level::Project,
            origin: "project".into(),
            directory: String::new(),
            sha256: Sha256::digest(text.as_bytes()).into(),
        },
        text,
    };
    let candidates = [c];
    let plan = instructions::resolve(&chat, "src/lib.rs", &candidates).unwrap();
    let selected = library.discover(&chat).unwrap()[0].1.clone();
    let requests = [context::SkillRequest {
        selection: &selected,
        activation: Activation::Suggested,
        resources: &["references/help.md"],
    }];
    let bundle = context::assemble(&library, &chat, &plan, &candidates, &requests, 1024).unwrap();
    assert_eq!(
        bundle
            .fragments()
            .iter()
            .map(|f| f.text.as_str())
            .collect::<Vec<_>>(),
        vec![text, "# Review\n", "help"]
    );
    assert_eq!(bundle.total_bytes(), text.len() + 9 + 4);
    assert!(bundle.revalidate(&library, &candidates, &requests).is_ok());
    assert!(matches!(
        context::assemble(&library, &chat, &plan, &candidates, &requests, 4),
        Err(Error::Limit)
    ));
}
#[test]
fn context_fails_closed_for_binary_scripts_duplicates_and_revocation() {
    let (mut library, hash) = fixture();
    let chat = scope(true, true);
    let plan = instructions::resolve(&chat, "src/lib.rs", &[]).unwrap();
    let selected = library.discover(&chat).unwrap()[0].1.clone();
    for resource in ["assets/logo.bin", "scripts/check.sh", "missing"] {
        let request = [context::SkillRequest {
            selection: &selected,
            activation: Activation::Suggested,
            resources: &[resource],
        }];
        assert!(context::assemble(&library, &chat, &plan, &[], &request, 1024).is_err());
    }
    let dup = [context::SkillRequest {
        selection: &selected,
        activation: Activation::Suggested,
        resources: &["references/help.md", "references/help.md"],
    }];
    assert!(matches!(
        context::assemble(&library, &chat, &plan, &[], &dup, 1024),
        Err(Error::Collision)
    ));
    let req = [context::SkillRequest {
        selection: &selected,
        activation: Activation::Suggested,
        resources: &[],
    }];
    let context = context::assemble(&library, &chat, &plan, &[], &req, 1024).unwrap();
    library
        .assign(2, &chat, "fixture", &hash, SkillMode::Off)
        .unwrap();
    assert_eq!(context.revalidate(&library, &[], &req), Err(Error::Stale));
}
#[test]
fn physical_import_export_roundtrip_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    // On systems where the default temporary path has a symlink ancestor,
    // use its actual canonical directory for this trusted fixture.
    let parent = dir.path().canonicalize().unwrap();
    let (library, hash) = fixture();
    let package = library.export(2, "fixture", &hash).unwrap();
    let root = package_io::export_new(&parent, &package, &hash).unwrap();
    let imported = package_io::import_directory(&root, "local").unwrap();
    assert_eq!(
        imported.with_package(review_package).unwrap().review_sha256,
        hash
    );
    assert!(package_io::export_new(&parent, &package, &hash).is_err());
    let source = package_io::import_file(&root.join("SKILL.md"), "fixture", "local").unwrap();
    assert_eq!(source.source, SOURCE);
    assert!(source.resources.is_empty());
    fs::write(root.join(".env"), b"secret").unwrap();
    assert!(package_io::import_directory(&root, "local").is_err());
}
#[cfg(unix)]
#[test]
fn physical_import_rejects_symlinks_and_hardlinks() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let (library, hash) = fixture();
    let package = library.export(2, "fixture", &hash).unwrap();
    let root = package_io::export_new(&parent, &package, &hash).unwrap();
    let outside = parent.join("outside");
    fs::write(&outside, b"private").unwrap();
    let link = root.join("references/link.md");
    symlink(&outside, &link).unwrap();
    assert!(package_io::import_directory(&root, "local").is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&outside, &link).unwrap();
    assert!(package_io::import_directory(&root, "local").is_err());
}
