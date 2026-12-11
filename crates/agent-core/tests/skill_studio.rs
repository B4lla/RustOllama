#![cfg(feature = "skill-studio-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{Activation, Error, SkillCatalog, SkillMode, studio::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;

const SOURCE: &str = "---\r\nname: fixture\r\ndescription: >-\r\n  Review code\r\n  and tests.\r\nlicense: Apache-2.0\r\nmetadata:\r\n  version: \"1.0\"\r\nallowed-tools: Bash(git:*)\r\nvendor:\r\n  flags: [one, two]\r\n---\r\n# Review\r\n";
fn package<'a>(source: &'a str, resources: &'a [Resource<'a>], origin: &'a str) -> Package<'a> {
    Package {
        directory_name: "fixture",
        origin,
        source,
        resources,
    }
}
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
#[test]
fn parses_yaml_block_scalar_crlf_and_preserves_extension_bytes() {
    let p = parse_skill("fixture", SOURCE).unwrap();
    assert_eq!(p.header.description, "Review code and tests.");
    assert_eq!(p.header.metadata["version"], "1.0");
    assert_eq!(p.header.extension_keys, vec!["vendor"]);
    assert_eq!(p.body, "# Review\r\n");
    assert_eq!(p.original, SOURCE);
    assert_eq!(p.header.declared_tools.as_deref(), Some("Bash(git:*)"));
}
#[test]
fn rejects_duplicate_keys_aliases_tags_and_invalid_types() {
    for s in [
        "---\nname: fixture\nname: fixture\ndescription: good\n---\n",
        "---\nname: fixture\ndescription: &x good\nother: *x\n---\n",
        "---\nname: fixture\ndescription: !custom good\n---\n",
        "---\nname: fixture\ndescription: [one, two]\n---\n",
        "---\nname: fixture\ndescription: 123\n---\n",
        "---\nname: fixture\ndescription: good\nmetadata: {x: 1}\n---\n",
        "---\nname: fixture\ndescription: good\nvendor: {x: 1, x: 2}\n---\n",
        "---\nname: fixture\ndescription: good\nmetadata: {<<: x}\n---\n",
    ] {
        assert!(parse_skill("fixture", s).is_err(), "{s}");
    }
}
#[test]
fn rejects_directory_mismatch_and_bounds() {
    assert!(parse_skill("other", SOURCE).is_err());
    assert!(parse_skill("fixture", "name: fixture").is_err());
    let bad = format!(
        "---\nname: fixture\ndescription: {}\n---\n",
        "x".repeat(1025)
    );
    assert!(parse_skill("fixture", &bad).is_err());
    let deep = format!(
        "---\nname: fixture\ndescription: good\nvendor: {}x{}\n---\n",
        "[".repeat(30),
        "]".repeat(30)
    );
    assert!(parse_skill("fixture", &deep).is_err());
}
#[test]
fn package_is_deterministic_and_does_not_execute_scripts() {
    let a = [
        Resource {
            path: "scripts/check.sh",
            bytes: b"exit 99",
        },
        Resource {
            path: "references/help.md",
            bytes: b"hello",
        },
    ];
    let b = [
        Resource {
            path: a[1].path,
            bytes: a[1].bytes,
        },
        Resource {
            path: a[0].path,
            bytes: a[0].bytes,
        },
    ];
    let r = review_package(&package(SOURCE, &a, "global")).unwrap();
    assert_eq!(r, review_package(&package(SOURCE, &b, "global")).unwrap());
    assert_eq!(r.resources[1].kind, ResourceKind::Script);
    assert!(!serde_json::to_string(&r).unwrap().contains("exit 99"));
    assert_eq!(
        inspect_resource(
            &package(SOURCE, &a, "global"),
            &r.review_sha256,
            "scripts/check.sh"
        )
        .unwrap(),
        b"exit 99"
    );
}
#[test]
fn resource_paths_reject_traversal_aliases_and_secrets() {
    for p in [
        "../secret",
        "assets//x",
        "assets/.env",
        "assets/id.pem",
        "C:/file",
        "assets/NUL.txt",
        "SKILL.md",
        "assets/a:stream",
    ] {
        let a = [Resource {
            path: p,
            bytes: b"x",
        }];
        assert!(review_package(&package(SOURCE, &a, "global")).is_err());
    }
    for (a, b) in [
        ("assets/A/x", "assets/a/y"),
        ("assets/A", "assets/a"),
        ("assets/a", "assets/a/x"),
    ] {
        let r = [
            Resource {
                path: a,
                bytes: b"x",
            },
            Resource {
                path: b,
                bytes: b"y",
            },
        ];
        assert!(review_package(&package(SOURCE, &r, "global")).is_err());
    }
}
#[test]
fn update_diff_and_stale_resource_review() {
    let a = [
        Resource {
            path: "assets/a",
            bytes: b"old",
        },
        Resource {
            path: "assets/b",
            bytes: b"gone",
        },
    ];
    let b = [
        Resource {
            path: "assets/a",
            bytes: b"new",
        },
        Resource {
            path: "assets/c",
            bytes: b"add",
        },
    ];
    let old = package(SOURCE, &a, "global");
    let new = package(SOURCE, &b, "global");
    let diff = review_update(&old, &new).unwrap();
    assert!(!diff.source_changed && !diff.metadata_changed);
    assert_eq!(
        diff.resources.iter().map(|x| x.kind).collect::<Vec<_>>(),
        vec![
            ResourceChangeKind::Modified,
            ResourceChangeKind::Removed,
            ResourceChangeKind::Added
        ]
    );
    assert_eq!(
        inspect_resource(&new, &diff.previous_sha256, "assets/a"),
        Err(Error::Stale)
    );
}
#[test]
fn explicit_duplicate_choice_and_progressive_activation() {
    let packages = [
        package(SOURCE, &[], "global"),
        package(SOURCE, &[], "project"),
    ];
    let groups = review_catalog(&packages).unwrap();
    assert_eq!(groups[0].candidates.len(), 2);
    let r = &groups[0].candidates[1];
    let choice = PackageChoice {
        name: "fixture".into(),
        origin: r.origin.clone(),
        review_sha256: r.review_sha256.clone(),
    };
    let mut catalog = SkillCatalog::new(scope()).unwrap();
    catalog
        .replace_packages(&packages, std::slice::from_ref(&choice))
        .unwrap();
    assert_eq!(catalog.selected_mode("fixture"), Some(SkillMode::Off));
    assert!(catalog.discover().is_empty());
    catalog.select("fixture", SkillMode::Manual).unwrap();
    let items = catalog.discover();
    assert_eq!(items[0].metadata.origin, "project");
    assert_eq!(
        catalog.activate(&items[0].reference, Activation::Manual, SOURCE),
        Ok(SOURCE)
    );
    assert!(catalog.replace_packages(&packages, &[]).is_err());
    assert!(catalog.discover().is_empty());
    assert!(
        catalog
            .activate(&items[0].reference, Activation::Manual, SOURCE)
            .is_err()
    );
}
#[test]
fn resources_and_review_changes_invalidate_catalog_choice() {
    let a = [Resource {
        path: "references/a.md",
        bytes: b"a",
    }];
    let b = [Resource {
        path: "references/a.md",
        bytes: b"b",
    }];
    let r = review_package(&package(SOURCE, &a, "project")).unwrap();
    let c = PackageChoice {
        name: "fixture".into(),
        origin: r.origin,
        review_sha256: r.review_sha256,
    };
    let mut catalog = SkillCatalog::new(scope()).unwrap();
    assert_eq!(
        catalog.replace_packages(&[package(SOURCE, &b, "project")], &[c]),
        Err(Error::Stale)
    );
    assert!(catalog.discover().is_empty());
}
